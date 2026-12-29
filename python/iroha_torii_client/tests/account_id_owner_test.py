"""The account-ID owner module: class and curve reads, key binding and the Norito codec.

``_account_id`` is the one place the Python SDK reads an account ID or writes the
Rust ``AccountId`` by hand (``specs/account_id_commitment.md`` section 6.7). An ID
is the 50-byte commitment of section 2.3; its Norito encoding is the ``Vec<u8>``
of those bytes. The corpus is built with the SDK's commitment codec, which
``account_id_commitment_test.py`` checks against the Rust vectors, and the
section 10 vector V1 pins the Norito bytes.
"""

from __future__ import annotations

import json
import os
import re
import sys
import sysconfig
from pathlib import Path

import pytest
from client_test_support import torii_package_root
from iroha_torii_client._account_id import (
    ACCOUNT_CLASS_MULTISIG,
    ACCOUNT_CLASS_PROTOCOL,
    ACCOUNT_CLASS_SINGLE_KEY,
    ACCOUNT_CURVE_WIRE_TAGS,
    AccountIdLayoutError,
    account_curve_for_wire_tag,
    account_curve_wire_tag,
    account_id_binds_single_key,
    account_id_class,
    account_id_is_single_key,
    decode_account_id_norito,
    encode_account_id_norito,
    single_key_account_curve,
)
from iroha_torii_client.account_id_commitment import (
    AccountIdBytes,
    AccountIdCommitmentMember,
    algorithm_of_curve_id,
    canonical_members,
)

_REPO = Path(__file__).resolve().parents[3]
CURVE_PATH = _REPO / "crates/iroha_data_model/src/account/curve.rs"
ALGORITHM_PATH = _REPO / "crates/iroha_crypto/src/algorithm.rs"
VECTORS_PATH = _REPO / "fixtures/account/id_commitment_vectors.json"

CURVE_KEY_LENGTHS = {
    0x01: 32, 0x04: 33, 0x03: 48, 0x05: 96, 0x0A: 64, 0x0B: 64, 0x0C: 64,
    0x0D: 128, 0x0E: 128, 0x0F: 65, 0x02: 1952, 0x10: 2592, 0x11: 1312,
}

# Section 10 vector V1 (Ed25519, RFC 8032 test 1 key) and its default-layout
# Norito payload: the u64 count 50, then the ID.
V1_KEY = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
V1_ID = bytes.fromhex(
    "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10"
)
V1_NORITO = bytes.fromhex("3200000000000000") + V1_ID


def _key(curve: int, length: int, seed: int = 0) -> bytes:
    return bytes((index * 7 + curve * 13 + seed) % 237 for index in range(length))


def _single(curve: int, length: int) -> bytes:
    return AccountIdBytes.single_key(algorithm_of_curve_id(curve), _key(curve, length)).bytes


def _multisig(version: int, threshold: int, members) -> bytes:
    ordered = canonical_members(
        AccountIdCommitmentMember(algorithm_of_curve_id(curve), _key(curve, length, seed), weight)
        for curve, weight, length, seed in members
    )
    return AccountIdBytes.multisig(version, threshold, ordered).bytes


def _corpus():
    cases = {f"single-{curve:02x}": _single(curve, n) for curve, n in CURVE_KEY_LENGTHS.items()}
    cases["single-0f-long"] = _single(0x0F, 300)
    cases["multisig-one"] = _multisig(1, 1, [(0x01, 1, 32, 1)])
    cases["multisig-mixed"] = _multisig(
        1, 3, [(0x01, 1, 32, 2), (0x02, 2, 1952, 3), (0x0F, 3, 65, 4)]
    )
    cases["multisig-all"] = _multisig(
        1, 7, [(curve, i + 1, n, i) for i, (curve, n) in enumerate(CURVE_KEY_LENGTHS.items())]
    )
    cases["protocol"] = AccountIdBytes.protocol(b"iroha:test:protocol", [b"field"]).bytes
    return cases


CORPUS = _corpus()


def test_torii_imports_use_the_selected_package():
    """All collected tests must use the wheel in installed mode, including direct file loads."""
    import iroha_torii_client
    from iroha_torii_client import _account_id

    source = Path(__file__).resolve().parents[1]
    if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") == "1":
        expected = Path(sysconfig.get_path("purelib")) / "iroha_torii_client"
        assert str(source.parent) not in sys.path
        assert "python.iroha_torii_client" not in sys.modules
    else:
        expected = source
    assert Path(iroha_torii_client.__file__).parent == expected
    assert Path(_account_id.__file__).parent == expected
    assert torii_package_root() == expected


def test_corpus_covers_every_curve_and_every_class():
    assert all(len(data) == 50 for data in CORPUS.values())
    assert {data[0] for data in CORPUS.values()} == {0x04, 0x0C, 0x14}
    assert {data[1] for name, data in CORPUS.items() if name.startswith("single")} == set(
        ACCOUNT_CURVE_WIRE_TAGS
    )
    assert set(CURVE_KEY_LENGTHS) == set(ACCOUNT_CURVE_WIRE_TAGS)
    assert len(set(CORPUS.values())) == len(CORPUS)


def test_v1_norito_payload_is_the_counted_id():
    assert AccountIdBytes.single_key("ed25519", V1_KEY).bytes == V1_ID
    assert encode_account_id_norito(V1_ID) == V1_NORITO
    assert decode_account_id_norito(V1_NORITO) == V1_ID


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_owner_encoder_writes_the_counted_id(name):
    assert encode_account_id_norito(CORPUS[name]) == (50).to_bytes(8, "little") + CORPUS[name]


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_owner_decoder_inverts_the_encoder(name):
    assert decode_account_id_norito(encode_account_id_norito(CORPUS[name])) == CORPUS[name]


def test_every_rust_vector_round_trips_through_the_norito_codec():
    vectors = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))["positive"]
    assert vectors
    for vector in vectors:
        data = bytes.fromhex(vector["id_hex"])
        assert decode_account_id_norito(encode_account_id_norito(data)) == data


def _rust_curve_wire_tags():
    algorithm_source = ALGORITHM_PATH.read_text(encoding="utf-8")
    enum = re.search(r"pub enum Algorithm \{(.*?)\n\}", algorithm_source, re.S)
    assert enum, "algorithm.rs no longer defines `pub enum Algorithm`"
    tags = {name: int(tag) for name, tag in re.findall(r"^\s*(\w+) = (\d+),", enum.group(1), re.M)}
    curve_source = CURVE_PATH.read_text(encoding="utf-8")
    curve_ids = {
        name: int(value)
        for name, value in re.findall(r"pub const (\w+): Self = Self\((\d+)\);", curve_source)
    }
    body = re.search(
        r"pub const fn from_algorithm\(algorithm: Algorithm\) -> Self \{(.*?)\n    \}",
        curve_source,
        re.S,
    )
    assert body, "curve.rs no longer defines `CurveId::from_algorithm`"
    arms = re.findall(r"Algorithm::(\w+) => Self::(\w+),", body.group(1))
    assert {variant for variant, _ in arms} == set(tags)
    return {curve_ids[constant]: tags[variant] for variant, constant in arms}


def test_curve_table_maps_every_rust_account_curve_to_its_wire_tag():
    expected = _rust_curve_wire_tags()
    assert len(expected) == 13
    assert ACCOUNT_CURVE_WIRE_TAGS == expected
    for curve, tag in expected.items():
        assert account_curve_wire_tag(curve) == tag
        assert account_curve_for_wire_tag(tag) == curve
    with pytest.raises(AccountIdLayoutError, match="unsupported public-key curve 6"):
        account_curve_wire_tag(6)
    with pytest.raises(AccountIdLayoutError):
        account_curve_for_wire_tag(13)


def test_class_accessor_reads_the_header():
    for name, data in CORPUS.items():
        expected = {
            "single": ACCOUNT_CLASS_SINGLE_KEY,
            "multisig": ACCOUNT_CLASS_MULTISIG,
            "protocol": ACCOUNT_CLASS_PROTOCOL,
        }[name.split("-")[0]]
        assert account_id_class(data) == expected
        assert account_id_is_single_key(data) is (expected == ACCOUNT_CLASS_SINGLE_KEY)
    # The retired embedded-controller headers and malformed IDs are refused.
    for data in (
        b"",
        b"\x02\x00\x01\x20" + bytes(32),
        b"\x0a" + bytes(49),
        b"\x04\x00" + bytes(48),
        CORPUS["single-01"][:-1],
        CORPUS["single-01"] + b"\x00",
    ):
        with pytest.raises(AccountIdLayoutError):
            account_id_class(data)


def test_layout_errors_carry_the_parser_code():
    with pytest.raises(AccountIdLayoutError) as failure:
        account_id_class(CORPUS["single-01"][:-1])
    assert failure.value.code == "ERR_INVALID_LENGTH"
    with pytest.raises(AccountIdLayoutError) as failure:
        account_id_class(b"\x04\x00" + bytes(48))
    assert failure.value.code == "ERR_INVALID_CURVE_BYTE"


def test_norito_decoder_reads_exactly_one_counted_id():
    encoded = encode_account_id_norito(CORPUS["single-01"])
    for bad in (
        encoded + b"\x00",
        encoded[:-1],
        encoded[:7],
        (49).to_bytes(8, "little") + CORPUS["single-01"][:49],
        (51).to_bytes(8, "little") + CORPUS["single-01"] + b"\x00",
        (50).to_bytes(8, "little") + b"\x02" + CORPUS["single-01"][1:],
    ):
        with pytest.raises(AccountIdLayoutError):
            decode_account_id_norito(bad)
    with pytest.raises(AccountIdLayoutError):
        encode_account_id_norito(CORPUS["single-01"][:-1])


def test_binding_and_curve_accessor_recompute_the_id():
    # AccountId::new(key) == account: the curve and every key byte, never a prefix.
    for curve, length in CURVE_KEY_LENGTHS.items():
        canonical = CORPUS[f"single-{curve:02x}"]
        key = _key(curve, length)
        assert single_key_account_curve(canonical) == curve
        assert account_id_binds_single_key(canonical, curve, key)
        assert not account_id_binds_single_key(canonical, curve, key[:-1])
        assert not account_id_binds_single_key(canonical, curve, key + b"\x00")
        assert not account_id_binds_single_key(canonical, curve, _key(curve, length, 1))
        other = 0x01 if curve != 0x01 else 0x04
        assert not account_id_binds_single_key(canonical, other, key)
    assert account_id_binds_single_key(CORPUS["single-0f-long"], 0x0F, _key(0x0F, 300))
    assert account_id_binds_single_key(V1_ID, 0x01, V1_KEY)
    # Multisig and protocol accounts, malformed bytes and unknown curves bind no key.
    assert not account_id_binds_single_key(CORPUS["multisig-one"], 0x01, _key(0x01, 32, 1))
    assert not account_id_binds_single_key(CORPUS["protocol"], 0x01, V1_KEY)
    assert not account_id_binds_single_key(V1_ID[:-1], 0x01, V1_KEY)
    assert not account_id_binds_single_key(V1_ID, 0x06, V1_KEY)
    assert not account_id_binds_single_key(V1_ID, True, V1_KEY)
    for name in ("multisig-one", "protocol"):
        with pytest.raises(AccountIdLayoutError, match="not single-key"):
            single_key_account_curve(CORPUS[name])
