"""Account ID commitment checks against the normative vectors of specs/account_id_commitment.md section 10."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest

# Load the standard-library module without the package's HTTP imports.
MODULE_PATH = Path(__file__).resolve().parents[1] / "account_id_commitment.py"
MODULE_SPEC = importlib.util.spec_from_file_location(
    "iroha_torii_client_account_id_commitment_test_module", MODULE_PATH
)
assert MODULE_SPEC is not None and MODULE_SPEC.loader is not None
COMMITMENT = importlib.util.module_from_spec(MODULE_SPEC)
sys.modules[MODULE_SPEC.name] = COMMITMENT
MODULE_SPEC.loader.exec_module(COMMITMENT)

AccountIdBytes = COMMITMENT.AccountIdBytes
AccountIdClass = COMMITMENT.AccountIdClass
Member = COMMITMENT.AccountIdCommitmentMember

FIXTURE = json.loads(
    (Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_vectors.json").read_text(
        encoding="utf-8"
    )
)
POSITIVE = {vector["case_id"]: vector for vector in FIXTURE["positive"]}
NEGATIVE = {vector["case_id"]: vector for vector in FIXTURE["negative"]}
DISCRIMINANTS = FIXTURE["layout"]["chain_discriminants"]
CLASS_BY_NAME = {"single": AccountIdClass.SINGLE_KEY, "multisig": AccountIdClass.MULTISIG, "protocol": AccountIdClass.PROTOCOL}


def _members(controller):
    return [
        Member(member["algorithm"], bytes.fromhex(member["public_key_hex"]), member["weight"])
        for member in controller["members"]
    ]


def _preimage(vector):
    if "protocol" in vector:
        protocol = vector["protocol"]
        return COMMITMENT.protocol_preimage(
            bytes.fromhex(protocol["domain_hex"]), [bytes.fromhex(field) for field in protocol["fields_hex"]]
        )
    controller = vector["controller"]
    if controller["kind"] == "single":
        return COMMITMENT.single_key_preimage(controller["algorithm"], bytes.fromhex(controller["public_key_hex"]))
    return COMMITMENT.multisig_preimage(controller["version"], controller["threshold"], _members(controller))


def _id(vector):
    if "protocol" in vector:
        protocol = vector["protocol"]
        return AccountIdBytes.protocol(
            bytes.fromhex(protocol["domain_hex"]), [bytes.fromhex(field) for field in protocol["fields_hex"]]
        )
    controller = vector["controller"]
    if controller["kind"] == "single":
        return AccountIdBytes.single_key(controller["algorithm"], bytes.fromhex(controller["public_key_hex"]))
    return AccountIdBytes.multisig(controller["version"], controller["threshold"], _members(controller))


def _witness_id(witness):
    if witness["kind"] == "single":
        if "key_from" in witness:
            controller = POSITIVE[witness["key_from"]]["controller"]
            return AccountIdBytes.single_key(controller["algorithm"], bytes.fromhex(controller["public_key_hex"]))
        return AccountIdBytes.single_key(witness["algorithm"], bytes.fromhex(witness["public_key_hex"]))
    assert witness["kind"] == "multisig"
    controller = POSITIVE[witness["members_from"]]["controller"]
    return AccountIdBytes.multisig(1, controller["threshold"], _members(controller))


def _code(function, *arguments):
    with pytest.raises(COMMITMENT.AccountIdCommitmentError) as error:
        function(*arguments)
    return error.value.code


def test_commitment_parameters_and_check_values_match_the_fixture():
    commitment = FIXTURE["commitment"]
    assert commitment["function"] == "blake2b"
    assert commitment["digest_len"] == COMMITMENT.DIGEST_LENGTH
    assert commitment["key_len"] == 0
    assert commitment["personalization_ascii"] == COMMITMENT.PERSONALIZATION.decode("ascii")
    assert bytes.fromhex(commitment["personalization_hex"]) == COMMITMENT.PERSONALIZATION
    assert bytes.fromhex(commitment["salt_hex"]) == bytes(16)
    for check in commitment["check_values"]:
        data = bytes.fromhex(check["input_hex"])
        if check["digest_len"] == COMMITMENT.DIGEST_LENGTH:
            assert COMMITMENT.account_id_digest(data).hex() == check["digest_hex"]
        else:
            assert check["digest_len"] == 32
            digest = hashlib.blake2b(data, digest_size=32, person=COMMITMENT.PERSONALIZATION).digest()
            assert digest.hex() == check["digest_hex"]
            assert COMMITMENT.account_id_digest(data)[:32].hex() != check["digest_hex"]
    layout = FIXTURE["layout"]
    assert layout["id_len"] == COMMITMENT.ACCOUNT_ID_LENGTH
    assert layout["headers"] == {
        "single": AccountIdClass.SINGLE_KEY.header,
        "multisig": AccountIdClass.MULTISIG.header,
        "protocol": AccountIdClass.PROTOCOL.header,
    }


def test_curve_identifiers_follow_the_table_and_never_the_wire_tag():
    assert len(FIXTURE["algorithms"]) == 13
    for entry in FIXTURE["algorithms"]:
        assert COMMITMENT.account_curve_id(entry["algorithm"]) == entry["curve_id"]
        assert COMMITMENT.algorithm_of_curve_id(entry["curve_id"]) == entry["algorithm"]
        assert entry["public_key_wire_tag"] != entry["curve_id"]
    assert COMMITMENT.algorithm_of_curve_id(0) is None
    assert COMMITMENT.algorithm_of_curve_id(6) is None
    assert COMMITMENT.account_curve_id("Ed25519") is None


@pytest.mark.parametrize("case_id", sorted(POSITIVE))
def test_positive_vector_reproduces_its_preimage_id_and_literals(case_id):
    vector = POSITIVE[case_id]
    preimage = _preimage(vector)
    assert preimage.hex() == vector["preimage_hex"]
    assert len(preimage) == vector["preimage_len"]
    assert hashlib.blake2b(preimage, digest_size=32).hexdigest() == vector["preimage_blake2b256_hex"]

    expected = bytes.fromhex(vector["id_hex"])
    account_id = _id(vector)
    assert account_id.bytes == expected
    assert COMMITMENT.account_id_digest(preimage) == expected[2:]
    assert account_id.digest == expected[2:]
    assert account_id.canonical_hex == vector["canonical_hex"]
    assert AccountIdBytes.parse(expected) == account_id
    assert AccountIdBytes.from_canonical_hex(vector["canonical_hex"]) == account_id
    assert account_id.account_class is CLASS_BY_NAME[vector["class"]]
    if account_id.account_class is AccountIdClass.SINGLE_KEY:
        assert account_id.curve_id == vector["controller"]["curve_id"]
        assert account_id.single_key_algorithm == vector["controller"]["algorithm"]
    else:
        assert account_id.curve_id is None
        assert account_id.single_key_algorithm is None

    assert sorted(vector["i105"]) == ["sora", "test"]
    for sentinel, literal in vector["i105"].items():
        discriminant = DISCRIMINANTS[sentinel]
        assert account_id.to_i105(discriminant) == literal
        assert AccountIdBytes.from_i105(literal, discriminant) == account_id
        assert AccountIdBytes.from_i105(literal) == account_id
        assert len(literal) == vector["i105_chars"]
        assert len(literal.encode("utf-8")) == vector["i105_utf8_bytes"]


def test_multisig_members_are_hashed_only_in_canonical_order():
    controller = POSITIVE["V8"]["controller"]
    canonical = _members(controller)
    threshold = controller["threshold"]
    assert COMMITMENT.canonical_members(reversed(canonical)) == canonical
    forbidden = NEGATIVE["N15"]
    wire_tag_order = [
        next(member for member in canonical if member.algorithm == name)
        for name in forbidden["witness"]["member_order"]
    ]
    assert len(wire_tag_order) == len(canonical)

    def reason(body):
        with pytest.raises(COMMITMENT.AccountIdCommitmentInputError) as error:
            body()
        return error.value.reason

    assert reason(lambda: AccountIdBytes.multisig(1, threshold, wire_tag_order)) == "NonCanonicalMemberOrder"
    assert reason(lambda: COMMITMENT.multisig_preimage(1, threshold, canonical + [canonical[3]])) == "NonCanonicalMemberOrder"
    assert reason(lambda: AccountIdBytes.multisig(2, threshold, canonical)) == "UnsupportedPolicyVersion"
    assert reason(lambda: AccountIdBytes.multisig(1, 0, canonical)) == "ZeroThreshold"
    assert reason(lambda: AccountIdBytes.multisig(1, 6, canonical)) == "ThresholdAboveTotalWeight"
    assert reason(lambda: AccountIdBytes.multisig(1, 1, [])) == "MemberCount"
    assert reason(lambda: Member("ed25519", bytes(32), 0)) == "ZeroWeight"
    assert reason(lambda: AccountIdBytes.single_key("ed448", bytes(57))) == "UnknownAlgorithm"
    assert AccountIdBytes.parse(bytes.fromhex(forbidden["forbidden_id_hex"])) != AccountIdBytes.multisig(
        1, threshold, canonical
    )


def test_every_negative_vector_of_the_parser_text_and_hex_layers_fails_with_its_code():
    assert len(NEGATIVE) == 22
    checked = set()
    for case_id, vector in NEGATIVE.items():
        layer = vector["layer"]
        if layer == "id_bytes":
            data = bytes.fromhex(vector["input_hex"])
            if vector["outcome"] == "parses":
                parsed = AccountIdBytes.parse(data)
                assert parsed.account_class is CLASS_BY_NAME[vector["parsed"]["class"]], case_id
                assert parsed.curve_id == vector["parsed"].get("curve_id"), case_id
                if "admission" in vector:
                    assert _witness_id(vector["admission"]["witness"]) != parsed, case_id
            else:
                assert _code(AccountIdBytes.parse, data) == vector["expected_error"], case_id
            checked.add(case_id)
        elif layer == "i105":
            code = _code(AccountIdBytes.from_i105, vector["input"], vector["chain_discriminant"])
            assert code == vector["expected_error"], case_id
            checked.add(case_id)
        elif layer == "hex":
            code = _code(AccountIdBytes.from_canonical_hex, vector["input"])
            assert code == vector["expected_error"], case_id
            checked.add(case_id)
        else:
            # Admission steps (W1 to W4) belong to the node. The SDK's share is that the ID it
            # computes from a mismatching witness never equals the authority.
            assert layer == "admission", case_id
            if vector["expected_error"] == "AuthorityWitnessMismatch":
                authority = vector["authority"]
                authority_hex = POSITIVE[authority]["id_hex"] if authority in POSITIVE else NEGATIVE[authority]["input_hex"]
                assert _witness_id(vector["witness"]) != AccountIdBytes.parse(bytes.fromhex(authority_hex)), case_id
    assert checked == {
        "N1", "N2a", "N2b", "N3", "N4", "N5", "N6", "N7", "N8", "N9", "N10", "N11", "N12", "N13", "N14", "N21",
    }


def test_parser_and_hex_decoder_follow_the_section_2_3_order():
    digest = bytes.fromhex(POSITIVE["V1"]["id_hex"])[2:]
    assert _code(AccountIdBytes.parse, b"") == "ERR_INVALID_LENGTH"
    assert _code(AccountIdBytes.parse, b"\x3f") == "ERR_UNEXPECTED_EXTENSION_FLAG"
    assert _code(AccountIdBytes.parse, b"\x3e") == "ERR_UNKNOWN_ADDRESS_CLASS"
    assert _code(AccountIdBytes.parse, b"\x22") == "ERR_INVALID_HEADER_VERSION"
    assert _code(AccountIdBytes.parse, b"\x02") == "ERR_INVALID_NORM_VERSION"
    assert _code(AccountIdBytes.parse, b"\x04") == "ERR_INVALID_LENGTH"
    assert _code(AccountIdBytes.parse, b"\x14\x01" + digest) == "ERR_INVALID_CURVE_BYTE"
    assert AccountIdBytes.parse(b"\x04\xff" + digest).single_key_algorithm is None

    assert _code(AccountIdBytes.from_canonical_hex, "0401") == "ERR_INVALID_HEX_ADDRESS"
    assert _code(AccountIdBytes.from_canonical_hex, "0x040") == "ERR_INVALID_HEX_ADDRESS"
    assert _code(AccountIdBytes.from_canonical_hex, "0X04") == "ERR_INVALID_HEX_ADDRESS"
    assert _code(AccountIdBytes.from_canonical_hex, "0x") == "ERR_INVALID_LENGTH"
    assert _code(AccountIdBytes.from_canonical_hex, "0x0201") == "ERR_INVALID_NORM_VERSION"
    assert _code(AccountIdBytes.from_canonical_hex, "0x0401") == "ERR_INVALID_LENGTH"


def test_text_decoder_refuses_another_chain_and_non_canonical_spellings():
    sora = POSITIVE["V1"]["i105"]["sora"]
    assert _code(AccountIdBytes.from_i105, sora, DISCRIMINANTS["test"]) == "ERR_UNEXPECTED_NETWORK_PREFIX"
    assert _code(AccountIdBytes.from_i105, "x" + sora) == "ERR_MISSING_I105_SENTINEL"
    assert _code(AccountIdBytes.from_i105, "sora0" + sora[4:]) == "ERR_INVALID_I105_CHAR"
    assert _code(AccountIdBytes.from_i105, "soraQ") == "ERR_I105_TOO_SHORT"
    account_id = AccountIdBytes.from_i105(sora)
    assert account_id.to_i105(42).startswith("n42")
    assert AccountIdBytes.from_i105(account_id.to_i105(42)) == account_id
    assert account_id.to_i105(0).startswith("dev")
    assert AccountIdBytes.from_i105(account_id.to_i105(0)) == account_id


def test_ids_order_by_their_bytes():
    ids = sorted(AccountIdBytes.parse(bytes.fromhex(vector["id_hex"])) for vector in POSITIVE.values())
    assert [account_id.account_class for account_id in ids[:6]] == [AccountIdClass.SINGLE_KEY] * 6
    assert ids[-1].account_class is AccountIdClass.PROTOCOL
    assert len({*ids}) == len(ids)
    assert repr(ids[0]).startswith("AccountIdBytes(0x04")
