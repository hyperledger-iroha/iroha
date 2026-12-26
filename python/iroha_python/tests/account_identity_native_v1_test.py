"""Account identity parity against the required native owner (50-byte IDs, section 2.3).

The ID carries no key: single-key items are checked as text and bytes, multisig
items are rebuilt from their policy, and key admission is checked on keys alone.
"""
from __future__ import annotations

import json
from pathlib import Path

import pytest
from norito.header import NoritoHeader
from iroha_native import require_account_codec_v1
from iroha_torii_client import _account_id
from iroha_torii_client.account_id_commitment import algorithm_of_curve_id

from iroha_python import AccountAddress
from iroha_python.address import CurveId, MultisigMember
from iroha_python.crypto import AccountId

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = json.loads(
    (ROOT / "fixtures/account/multisig_wire_v1.json").read_text(encoding="utf-8")
)


@pytest.mark.parametrize("algorithm", ["ml-dsa", "ml-dsa-87", "ed25519", "sm2", "gost3410-2012-256-paramset-a"])
def test_external_transaction_signature_uses_exact_authority_algorithm(algorithm):
    from iroha_python import crypto

    native = require_account_codec_v1()
    pair = crypto.derive_keypair_from_seed(bytes([0x52]) * 32, algorithm)
    authority = AccountAddress.from_account(public_key=pair.public_key, algorithm=algorithm).to_i105(753)
    network = native.NetworkId.parse("hash:" + "A5" * 32 + "#95D7")
    fee = json.dumps({"payer": "authority", "value": {"charge_limits": [], "gas_limit": None}})
    builder = native.TransactionBuilder(network, authority, fee, chain_discriminant=753)
    builder.add_instruction(native.Instruction.register_account(authority, None))
    signature = crypto.sign(algorithm, pair.private_key, bytes(builder.payload_hash()))
    changed = bytearray(signature)
    changed[-1] ^= 1
    with pytest.raises(ValueError):
        builder.build_with_signature(bytes(changed), pair.public_key)
    envelope = builder.build_with_signature(signature, pair.public_key)
    assert envelope.authority == authority
    assert bytes(envelope.signature) == signature


def _malformed_keys():
    cases = [(1, b"\x01" + bytes(31)), (1, b"\xff" * 32), (4, b"\x02" + b"\xff" * 32),
             (3, b"\xff" * 48), (5, b"\xff" * 96), (2, bytes(1952))]
    cases += [(curve, b"\xff" * (128 if curve >= 13 else 64)) for curve in (10, 11, 12, 13, 14)]
    cases.append((15, b"\x00\x00\x04" + b"\xff" * 64))
    return cases


@pytest.mark.parametrize("item", FIXTURE["positive"], ids=lambda item: item["name"])
def test_every_account_owner_preserves_the_rust_fixture(item):
    native = require_account_codec_v1()
    assert FIXTURE["schema"] == "iroha.account.multisig-wire.v1"
    assert item["layout_flags"] == 0
    raw = bytes.fromhex(item["canonical_address_hex"])
    address = AccountAddress.from_canonical_bytes(raw)
    assert address.to_i105(753) == item["i105"]
    assert AccountAddress.parse_encoded(item["i105"]).canonical_bytes() == raw
    assert AccountAddress.from_i105(item["i105"]).canonical_bytes() == raw
    assert _account_id.decode_canonical_i105_account_id(item["i105"]) == raw
    assert _account_id.encode_i105_account_id(raw, 753) == item["i105"]
    assert str(AccountId(item["i105"])) == item["i105"]
    text, frame = native._encode_account_id_v1(item["i105"])
    assert text == item["i105"]
    assert bytes(frame) == bytes.fromhex(item["account_id_frame_hex"])
    _, payload = NoritoHeader.decode(bytes(frame), expected_flags=item["layout_flags"])
    assert payload == len(raw).to_bytes(8, "little") + raw
    # Generic typed instruction identities retain the exact account ID.
    instructions = (
        native.Instruction.register_account(item["i105"], None),
        native.Instruction.set_account_key_value(item["i105"], "label", "full-controller"),
        native.Instruction.remove_account_key_value(item["i105"], "label"),
        native.Instruction.grant_account_permission(item["i105"], "CanSetAccountKeyValue"),
        native.Instruction.revoke_account_permission(item["i105"], "CanSetAccountKeyValue"),
    )
    for instruction in instructions:
        encoded = instruction.to_json()
        assert native.Instruction.from_json(encoded, chain_discriminant=753).to_json() == encoded
    network = native.NetworkId.parse("hash:" + "A5" * 32 + "#95D7")
    builder = native.TransactionBuilder(network, item["i105"], json.dumps({"payer": "authority", "value": {"charge_limits": [], "gas_limit": None}}), chain_discriminant=753)
    builder.add_instruction(instructions[0])
    assert json.loads(builder.payload_json())["authority"] == item["i105"]
    if item["name"] != "ed25519":
        # Unsigned raw Ed25519 signing and malformed external signatures remain invalid for this authority.
        with pytest.raises(ValueError):
            builder.sign(bytes(32))
        with pytest.raises(ValueError):
            builder.build_with_signature(bytes(64), bytes(32))
    assert len(raw) == 50
    policy = item["policy"]
    if policy is None:
        assert raw[0] == 0x04
        assert AccountAddress.from_canonical_bytes(raw).curve == CurveId.from_algorithm(item["name"])
    else:
        members = tuple(MultisigMember(CurveId(member["curve_id"]), bytes.fromhex(member["public_key_hex"]), member["weight"]) for member in policy["members"])
        rebuilt = AccountAddress.from_multisig_policy(version=policy["version"], threshold=policy["threshold"], members=members[::-1])
        assert rebuilt.canonical_bytes() == raw
        assert rebuilt.curve is None
    for padding in (" ", "\t", "\r\n", "\u00a0", "\u2003", "\u202f", "\u3000"):
        for literal in (padding + item["i105"], item["i105"] + padding):
            for parse in (AccountAddress.parse_encoded, AccountAddress.from_i105, AccountId, _account_id.decode_canonical_i105_account_id):
                with pytest.raises(ValueError):
                    parse(literal)


@pytest.mark.parametrize("curve,key", _malformed_keys())
def test_complete_native_owner_rejects_all_twelve_malformed_keys(curve, key):
    native = require_account_codec_v1()
    algorithm = algorithm_of_curve_id(curve)
    for operation in (
        lambda: native._admit_account_public_key_v1(curve, key),
        lambda: AccountAddress.from_account(public_key=key, algorithm=algorithm),
        lambda: MultisigMember(CurveId(curve), key, 1),
    ):
        with pytest.raises(ValueError):
            operation()
    with pytest.raises(ValueError, match="invalid account public key"):
        native._admit_account_public_key_v1(curve, key)


def test_loaded_native_owner_rejects_replaced_or_removed_module(monkeypatch):
    import sys
    import types

    from iroha_native import NativeUnavailableError

    native = require_account_codec_v1()
    fake = types.ModuleType(native.__name__)
    fake.__dict__.update(native.__dict__)
    fake._validate_account_address_v1 = lambda _value: None
    with monkeypatch.context() as patch:
        patch.setitem(sys.modules, native.__name__, fake)
        with pytest.raises(NativeUnavailableError, match="replaced its native owner module"):
            require_account_codec_v1()
    assert require_account_codec_v1() is native
    with monkeypatch.context() as patch:
        patch.delitem(sys.modules, native.__name__)
        with pytest.raises(NativeUnavailableError, match="replaced its native owner module"):
            require_account_codec_v1()
    assert require_account_codec_v1() is native


def test_public_key_coercion_is_bounded_before_allocation():
    # An integer is a byte allocation request to bytes(), never a public key.
    for key in (64 * 1024 * 1024, iter((1, 2, 3)), bytes(65536)):
        for constructor in (
            lambda key=key: AccountAddress.from_account(public_key=key, algorithm="ed25519"),
            lambda key=key: MultisigMember(CurveId.ED25519, key, 1),
        ):
            with pytest.raises(ValueError, match="bytes-like|positive u16"):
                constructor()
