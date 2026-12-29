"""Account ID commitment checks against the normative vectors of specs/account_id_commitment.md section 10."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest
from client_test_support import torii_package_root

# Load the standard-library module without the package's HTTP imports.
MODULE_PATH = torii_package_root() / "account_id_commitment.py"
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
    """The ID a witness commits to; raises the input error of a malformed witness."""

    if witness["kind"] == "single":
        if "key_from" in witness:
            controller = POSITIVE[witness["key_from"]]["controller"]
            return AccountIdBytes.single_key(controller["algorithm"], bytes.fromhex(controller["public_key_hex"]))
        return AccountIdBytes.single_key(witness["algorithm"], bytes.fromhex(witness["public_key_hex"]))
    assert witness["kind"] == "multisig"
    controller = POSITIVE[witness["members_from"]]["controller"]
    members = _members(controller)
    if "member_order" in witness:
        members = [next(member for member in members if member.algorithm == name) for name in witness["member_order"]]
    return AccountIdBytes.multisig(controller["version"], controller["threshold"], members)


def _witness_class(witness):
    return AccountIdClass.SINGLE_KEY if witness["kind"] == "single" else AccountIdClass.MULTISIG


def _authority_id(name):
    if name in POSITIVE:
        return AccountIdBytes.parse(bytes.fromhex(POSITIVE[name]["id_hex"]))
    return AccountIdBytes.parse(bytes.fromhex(NEGATIVE[name]["input_hex"]))


def _code(function, *arguments):
    with pytest.raises(COMMITMENT.AccountIdCommitmentError) as error:
        function(*arguments)
    return error.value.code


def _converting(monkeypatch, function, *arguments):
    """The error code of ``function`` and the digit counts of its base conversions."""

    conversions = []
    convert = COMMITMENT._bytes_of_base105

    def counted(digits):
        conversions.append(len(digits))
        return convert(digits)

    monkeypatch.setattr(COMMITMENT, "_bytes_of_base105", counted)
    try:
        return _code(function, *arguments), conversions
    finally:
        monkeypatch.setattr(COMMITMENT, "_bytes_of_base105", convert)


def _error(code):
    return COMMITMENT.AccountIdCommitmentError(code, code)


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
        assert AccountIdBytes.from_i105_for_discriminant(literal, discriminant) == account_id
        assert AccountIdBytes.from_i105(literal) == (discriminant, account_id)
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
                assert parsed.curve_id == vector["parsed"]["curve_id"], case_id
            else:
                assert vector["outcome"] == "error", case_id
                assert _code(AccountIdBytes.parse, data) == vector["expected_error"], case_id
            checked.add(case_id)
        elif layer == "i105":
            code = _code(AccountIdBytes.from_i105_for_discriminant, vector["input"], vector["chain_discriminant"])
            assert code == vector["expected_error"], case_id
            checked.add(case_id)
        elif layer == "hex":
            code = _code(AccountIdBytes.from_canonical_hex, vector["input"])
            assert code == vector["expected_error"], case_id
            checked.add(case_id)
        else:
            assert layer == "admission", case_id
    assert checked == {
        "N1", "N2a", "N2b", "N3", "N4", "N5", "N6", "N7", "N8", "N9", "N10", "N11", "N12", "N13", "N14", "N21",
    }


def test_admission_vectors_refuse_their_witness_binding():
    # Section 5.3 steps without a transaction, as the Rust vector test checks them: W1 (the
    # authority's class), W2 (the witness class), W3 (the witness commitment) and W4 (the
    # binding). W2b (N18, N19) is the node's multisig bundle check on a signed transaction;
    # here only its precondition is checked, that the witness itself binds to the authority.
    steps = {}
    for case_id, vector in NEGATIVE.items():
        admission = vector if vector["layer"] == "admission" else vector.get("admission")
        if admission is None:
            continue
        authority = _authority_id(admission["authority"])
        witness = admission["witness"]
        step = admission["expected_step"]
        steps[case_id] = step
        if step == "W1":
            assert authority.account_class is AccountIdClass.PROTOCOL, case_id
        elif step == "W2":
            assert _witness_class(witness) is not authority.account_class, case_id
        elif step == "W3":
            with pytest.raises(COMMITMENT.AccountIdCommitmentInputError) as error:
                _witness_id(witness)
            assert error.value.reason == "NonCanonicalMemberOrder", case_id
            forbidden = admission["forbidden_id_hex"]
            assert all(positive["id_hex"] != forbidden for positive in POSITIVE.values()), case_id
        elif step == "W4":
            assert _witness_class(witness) is authority.account_class, case_id
            assert _witness_id(witness) != authority, case_id
        else:
            assert step == "W2b", case_id
            assert _witness_id(witness) == authority, case_id
    assert steps == {
        "N13": "W4", "N14": "W4", "N15": "W3", "N16": "W1", "N17": "W2",
        "N18": "W2b", "N19": "W2b", "N20": "W4",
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


def test_sentinels_round_trip_and_refuse_another_chain():
    account_id = AccountIdBytes.parse(bytes.fromhex(POSITIVE["V1"]["id_hex"]))
    protocol = AccountIdBytes.parse(bytes.fromhex(POSITIVE["V7"]["id_hex"]))
    sora = account_id.to_i105(DISCRIMINANTS["sora"])
    assert _code(AccountIdBytes.from_i105_for_discriminant, sora, DISCRIMINANTS["test"]) == "ERR_UNEXPECTED_NETWORK_PREFIX"
    assert account_id.to_i105(0).startswith("devQ")
    assert AccountIdBytes.from_i105(account_id.to_i105(0)) == (0, account_id)
    for discriminant in (42, 421, 7, 65_535):
        for identifier in (account_id, protocol):
            literal = identifier.to_i105(discriminant)
            assert literal.startswith(f"n{discriminant}")
            assert AccountIdBytes.from_i105(literal) == (discriminant, identifier)
            assert AccountIdBytes.from_i105_for_discriminant(literal, discriminant) == identifier
        # A protocol ID's first base-105 digit is 1, spelled "2": its payload starts with a
        # digit, which a greedy reading of the sentinel would take as one more sentinel digit.
        assert protocol.to_i105(discriminant)[len(f"n{discriminant}")] == "2"
    assert _code(AccountIdBytes.from_i105_for_discriminant, account_id.to_i105(421), 42) == "ERR_UNEXPECTED_NETWORK_PREFIX"
    # The prefix is compared after decoding: another chain's corrupted literal reports its checksum.
    test = POSITIVE["V1"]["i105"]["test"]
    corrupted = test[:-1] + ("2" if test[-1] != "2" else "3")
    assert _code(AccountIdBytes.from_i105_for_discriminant, corrupted, DISCRIMINANTS["sora"]) == "ERR_CHECKSUM_MISMATCH"


def test_text_errors_follow_section_2_4():
    sora = POSITIVE["V1"]["i105"]["sora"]
    assert _code(AccountIdBytes.from_i105, sora[4:]) == "ERR_MISSING_I105_SENTINEL"
    assert _code(AccountIdBytes.from_i105, "x" + sora) == "ERR_MISSING_I105_SENTINEL"
    assert _code(AccountIdBytes.from_i105, "sora") == "ERR_I105_TOO_SHORT"
    assert _code(AccountIdBytes.from_i105, "soraQ") == "ERR_I105_TOO_SHORT"
    # A numeric spelling with a leading zero is no sentinel.
    assert _code(AccountIdBytes.from_i105, sora.replace("sora", "n0753", 1)) == "ERR_MISSING_I105_SENTINEL"
    assert _code(AccountIdBytes.from_i105, sora[:-1] + "0") == "ERR_INVALID_I105_CHAR"
    with pytest.raises(COMMITMENT.AccountIdCommitmentError) as error:
        AccountIdBytes.from_i105(sora[:-1] + "0")
    assert "'0'" in str(error.value)
    assert _code(AccountIdBytes.from_i105, "sora" + "2" * (COMMITMENT.MAX_I105_PAYLOAD_SYMBOLS + 1)) == "ERR_DECODE_RESOURCE_LIMIT"
    # The bound is checked before the alphabet.
    assert _code(AccountIdBytes.from_i105, "sora" + "0" * (COMMITMENT.MAX_I105_PAYLOAD_SYMBOLS + 1)) == "ERR_DECODE_RESOURCE_LIMIT"


def test_resource_bound_is_inclusive_and_counted_in_symbols(monkeypatch):
    bound = COMMITMENT.MAX_I105_PAYLOAD_SYMBOLS
    assert bound == 16_384
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, "sora" + "2" * bound)
    assert (code, conversions) == ("ERR_CHECKSUM_MISMATCH", [bound - 6])
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, "sora" + "2" * (bound + 1))
    assert (code, conversions) == ("ERR_DECODE_RESOURCE_LIMIT", [])
    # Symbols, not UTF-8 bytes: 6,000 kana are 18,000 bytes.
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, "sora" + "ｲ" * 6_000)
    assert (code, conversions) == ("ERR_CHECKSUM_MISMATCH", [6_000 - 6])
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, "sora" + "ｲ" * (bound + 1))
    assert (code, conversions) == ("ERR_DECODE_RESOURCE_LIMIT", [])


def test_numeric_sentinels_meet_the_resource_bound_before_any_conversion(monkeypatch):
    # In "n42..." the reading "n4" has the longest payload, one symbol more than "n42".
    bound = COMMITMENT.MAX_I105_PAYLOAD_SYMBOLS
    over = "n42" + "2" * bound
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105_for_discriminant, over, 42)
    assert (code, conversions) == ("ERR_DECODE_RESOURCE_LIMIT", [])
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, over)
    assert (code, conversions) == ("ERR_DECODE_RESOURCE_LIMIT", [])
    # At the bound every reading is long, and exactly one is converted.
    at_bound = "n42" + "2" * (bound - 1)
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, at_bound)
    assert (code, conversions) == ("ERR_CHECKSUM_MISMATCH", [bound - 6])
    code, conversions = _converting(monkeypatch, AccountIdBytes.from_i105_for_discriminant, at_bound, 42)
    assert (code, conversions) == ("ERR_CHECKSUM_MISMATCH", [bound - 1 - 6])


def test_numeric_readings_convert_every_short_payload_and_one_long_one(monkeypatch):
    # "n123A...": the readings n1, n12 and n123 have payloads of 68, 67 and 66 symbols.
    literal = "n123A" + "2" * 65
    _, conversions = _converting(monkeypatch, AccountIdBytes.from_i105, literal)
    assert conversions == [68 - 6, 66 - 6]
    _, conversions = _converting(monkeypatch, AccountIdBytes.from_i105_for_discriminant, literal, 12)
    assert conversions == [67 - 6, 66 - 6]


def test_numeric_retired_literal_reports_its_normalization_version():
    # N7 under the sentinel n123: n1 and n12 fail their checksum, n123 decodes to the
    # retired header byte.
    retired = NEGATIVE["N7"]["input"]
    assert retired.startswith("sora")
    respelled = retired.replace("sora", "n123", 1)
    assert _code(AccountIdBytes.from_i105, respelled) == "ERR_INVALID_NORM_VERSION"
    assert _code(AccountIdBytes.from_i105_for_discriminant, respelled, 123) == "ERR_INVALID_NORM_VERSION"
    assert _code(AccountIdBytes.from_i105_for_discriminant, respelled, 1) == "ERR_CHECKSUM_MISMATCH"
    # n753 spells the named chain sora as a number, so it is no reading.
    assert _code(AccountIdBytes.from_i105, retired.replace("sora", "n753", 1)) == "ERR_CHECKSUM_MISMATCH"


def test_two_ids_under_two_sentinels_are_ambiguous():
    resolve = COMMITMENT._resolve_numeric_readings
    single = AccountIdBytes.parse(bytes.fromhex(POSITIVE["V1"]["id_hex"]))
    protocol = AccountIdBytes.parse(bytes.fromhex(POSITIVE["V7"]["id_hex"]))
    both = [(4, ("id", protocol)), (42, ("id", single)), None, None, None]
    for expected in (None, 4, 42):
        assert _code(resolve, both, expected) == "ERR_UNSUPPORTED_ADDRESS_FORMAT"
    one = [(4, ("undecodable", _error("ERR_CHECKSUM_MISMATCH"))), (42, ("id", single)), None, None, None]
    assert resolve(one, 4) == (42, single)


def test_numeric_errors_prefer_the_expected_reading_then_parser_errors():
    resolve = COMMITMENT._resolve_numeric_readings
    readings = [
        (4, ("undecodable", _error("ERR_CHECKSUM_MISMATCH"))),
        (42, ("refused", _error("ERR_INVALID_NORM_VERSION"))),
        (422, ("unread", None)),
        (4222, ("undecodable", _error("ERR_INVALID_I105_CHAR"))),
        None,
    ]
    for expected in (None, 42, 422):
        assert _code(resolve, readings, expected) == "ERR_INVALID_NORM_VERSION"
    assert _code(resolve, readings, 4222) == "ERR_INVALID_I105_CHAR"
    assert _code(resolve, [readings[0], readings[3], None, None, None], None) == "ERR_CHECKSUM_MISMATCH"
    assert _code(resolve, [None] * 5, None) == "ERR_MISSING_I105_SENTINEL"


def test_no_literal_reads_as_an_id_under_two_sentinels():
    # The 66-symbol reading must be a protocol ID, whose first digit is 1; the 65-symbol
    # reading is its other 59 digits, whose header byte is 0x02 or 0x03, which no class has.
    for digest in (0x00, 0xFF):
        protocol = bytes((AccountIdClass.PROTOCOL.header, 0x00)) + bytes((digest,)) * 48
        digits = COMMITMENT._base105_digits(protocol)
        assert len(digits) == 60
        assert digits[0] == 1
        rest = COMMITMENT._bytes_of_base105(digits[1:])
        assert len(rest) == 50
        assert rest[0] in (0x02, 0x03)
        with pytest.raises(COMMITMENT.AccountIdCommitmentError):
            AccountIdBytes.parse(rest)


def test_base105_round_trips_leading_zero_bytes():
    number = bytes(3) + b"\xff" * 47
    digits = COMMITMENT._base105_digits(number)
    assert digits[:3] == [0, 0, 0]
    assert COMMITMENT._bytes_of_base105(digits) == number
    zero = bytes(50)
    assert COMMITMENT._base105_digits(zero) == [0] * 50
    assert COMMITMENT._bytes_of_base105([0] * 50) == zero


def test_ids_order_by_their_bytes():
    ids = sorted(AccountIdBytes.parse(bytes.fromhex(vector["id_hex"])) for vector in POSITIVE.values())
    assert [account_id.account_class for account_id in ids[:6]] == [AccountIdClass.SINGLE_KEY] * 6
    assert ids[-1].account_class is AccountIdClass.PROTOCOL
    assert len({*ids}) == len(ids)
    assert repr(ids[0]).startswith("AccountIdBytes(0x04")
