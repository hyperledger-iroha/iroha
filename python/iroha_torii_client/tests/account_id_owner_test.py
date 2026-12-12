"""The account-ID owner module: class, curve, key and policy reads and the Norito codec.

``_account_id`` is the one place the Python SDK reads an account ID or writes the
Rust ``AccountId`` by hand (``specs/account_id_commitment.md`` section 6.7). The
pinned digests are the outputs the three hand encoders it replaced produced over
this corpus before they moved onto it (identifier receipts, the multisig archive
in ``client.py`` and validator staking all agreed on every case), so a byte
change in the owner, or in a site that stops calling it, fails here.
"""

from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

import pytest

PACKAGE_ROOT = Path(__file__).resolve().parents[2]
if str(PACKAGE_ROOT) not in sys.path:
    sys.path.insert(0, str(PACKAGE_ROOT))

from iroha_torii_client._account_id import (  # noqa: E402
    ACCOUNT_CLASS_MULTISIG,
    ACCOUNT_CLASS_SINGLE_KEY,
    ACCOUNT_CURVE_WIRE_TAGS,
    AccountIdLayoutError,
    AccountKey,
    AccountMultisigMember,
    AccountMultisigPolicy,
    account_curve_for_wire_tag,
    account_curve_wire_tag,
    account_id_binds_single_key,
    account_id_class,
    account_id_is_single_key,
    decode_account_id_norito,
    encode_account_id_norito,
    read_account_controller,
    read_account_controller_prefix,
    single_key_account_curve,
)

_REPO = Path(__file__).resolve().parents[3]
CURVE_PATH = _REPO / "crates/iroha_data_model/src/account/curve.rs"
ALGORITHM_PATH = _REPO / "crates/iroha_crypto/src/algorithm.rs"

CURVE_KEY_LENGTHS = {
    0x01: 32, 0x04: 33, 0x03: 48, 0x05: 96, 0x0A: 64, 0x0B: 64, 0x0C: 64,
    0x0D: 128, 0x0E: 128, 0x0F: 65, 0x02: 1952, 0x10: 2592, 0x11: 1312,
}


def _key(curve: int, length: int, seed: int = 0) -> bytes:
    return bytes((index * 7 + curve * 13 + seed) % 237 for index in range(length))


def _single(curve: int, length: int) -> bytes:
    key = _key(curve, length)
    if length <= 0xFF:
        return bytes((0x02, 0x00, curve, length)) + key
    return bytes((0x02, 0x02, curve)) + length.to_bytes(2, "big") + key


def _multisig(version: int, threshold: int, members) -> bytes:
    out = bytearray((0x0A, 0x01, version)) + threshold.to_bytes(2, "big")
    out += len(members).to_bytes(2, "big")
    for curve, weight, length, seed in members:
        out += bytes((curve,)) + weight.to_bytes(2, "big") + length.to_bytes(2, "big")
        out += _key(curve, length, seed)
    return bytes(out)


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
    return cases


CORPUS = _corpus()

# SHA-256 of the Norito AccountId each pre-owner hand encoder wrote for the case.
OLD_SITE_DIGESTS = {
    "multisig-all": "bd72618c7b856ff4b1b5401b972f4f96f27343e9f475a5f093cc14e670f05f74",
    "multisig-mixed": "03ce9e8c182fc013180e126dc3d058c477a6c2869589a567a100ca4918b02ff4",
    "multisig-one": "193cfb75513879de3128fd602beea466bdb64846f33877480b140d4d6f7ab91f",
    "single-01": "f5f21e429647ccc85845cb561202d6fb0f249f2b13e0024832d18574c351c844",
    "single-02": "882f96ec1256a5adb0b0fe1a3e362425c3c24dc4e013a7c213380545285e0166",
    "single-03": "51b4b6c311cda228edf72e72de3482d0a26534d2cf81e6bef400414100376c2c",
    "single-04": "3769850f1dd256e2374b4d1f936af2a43ef246c1e13ffbbe0809769b43a18498",
    "single-05": "595031d67a50afa5a46d1f9fec77f0ec7434d8eb6e39bc63fd6713925c87dc33",
    "single-0a": "44e6a01d29ef16307aabd288c06b597dcedd8f0a135e997857e832c3390388a7",
    "single-0b": "b649e67e1b37a6cf5f4d93d1ed9384f5ea65a7d18d42a6aa1ce80879d20d8d43",
    "single-0c": "7a3752b0aa277b8ae64dbba84a24f4768dcb67bd928ab32fd82373c72009f22b",
    "single-0d": "df03550486569de3a7bb5b1834f0ed0c89854c253efa439721e763eb6fe8e661",
    "single-0e": "65745cea027dd5e1e494cf626b3daccd1a55eb013ef573370e6017ed547f47ae",
    "single-0f": "1756f0f9c2a152841203cc6fbe8f81ed88168ef3a0b54a5af1613b3d3daf5a11",
    "single-0f-long": "bf0889b5ad30282ac1175d8cae3f103d6fac2d65dd72c077a513c087744b4dc3",
    "single-10": "e308abf7672a140885bfdf624f29283e508e86c666bc95c3b91920bd9d780187",
    "single-11": "727b341f93fd7c190c294e0d62af92f3f49caac6d2e59b3ef295cb1c3ce66389",
}


def _digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def test_corpus_covers_every_curve_both_key_tags_and_multisig():
    assert set(CORPUS) == set(OLD_SITE_DIGESTS)
    assert {data[1] for data in CORPUS.values()} == {0, 1, 2}
    assert set(CURVE_KEY_LENGTHS) == set(ACCOUNT_CURVE_WIRE_TAGS)


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_owner_encoder_writes_the_old_sites_bytes(name):
    assert _digest(encode_account_id_norito(CORPUS[name])) == OLD_SITE_DIGESTS[name]


@pytest.mark.parametrize("name", sorted(CORPUS))
def test_owner_decoder_inverts_the_encoder(name):
    assert decode_account_id_norito(encode_account_id_norito(CORPUS[name])) == CORPUS[name]


def test_compact_single_key_layout_is_spelled_out():
    key = bytes(range(32))
    canonical = bytes((0x02, 0x00, 0x01, 0x20)) + key
    public_key = (33).to_bytes(8, "little") + b"".join(b"\x01" + bytes((b,)) for b in b"\x00" + key)
    assert encode_account_id_norito(canonical) == (
        (0).to_bytes(4, "little") + bytes((len(public_key),)) + public_key
    )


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


def test_class_accessor_reads_the_header_not_the_key_width():
    for name, data in CORPUS.items():
        expected = ACCOUNT_CLASS_MULTISIG if name.startswith("multisig") else ACCOUNT_CLASS_SINGLE_KEY
        assert account_id_class(data) == expected
        assert account_id_is_single_key(data) is (expected == ACCOUNT_CLASS_SINGLE_KEY)
    # Extended-tag keys (ML-DSA, ML-DSA-87, AIGIS, long SM2) are single-key accounts.
    for curve in (0x02, 0x10, 0x11):
        assert CORPUS[f"single-{curve:02x}"][1] == 2
        assert account_id_is_single_key(CORPUS[f"single-{curve:02x}"])
    for header in (b"", b"\x00", b"\x04", b"\x0c", b"\x03"):
        with pytest.raises(AccountIdLayoutError):
            account_id_class(header + bytes(40))


def test_controller_reader_returns_key_or_policy():
    assert read_account_controller(CORPUS["single-01"]) == AccountKey(0x01, _key(0x01, 32))
    assert read_account_controller(CORPUS["single-11"]) == AccountKey(0x11, _key(0x11, 1312))
    assert read_account_controller(CORPUS["multisig-mixed"]) == AccountMultisigPolicy(
        1,
        3,
        (
            AccountMultisigMember(0x01, 1, _key(0x01, 32, 2)),
            AccountMultisigMember(0x02, 2, _key(0x02, 1952, 3)),
            AccountMultisigMember(0x0F, 3, _key(0x0F, 65, 4)),
        ),
    )


@pytest.mark.parametrize(
    ("canonical", "message"),
    [
        (bytes((0x02, 0x02, 0x01, 0x00, 0x20)) + bytes(32), "compact controller tag"),
        (bytes((0x02, 0x02, 0x02, 0x07, 0xA0)) + bytes(1951), "invalid single-key controller"),
        (bytes((0x02, 0x00, 0x01, 0x20)) + bytes(31), "invalid single-key controller"),
        (bytes((0x02, 0x02, 0x02, 0x07)), "invalid account address payload"),
        (bytes((0x02, 0x03, 0x01, 0x00)), "invalid account address payload"),
        (bytes((0x02, 0x00)), "invalid account address payload"),
        (CORPUS["multisig-one"][:-1], "invalid multisig account width"),
        (CORPUS["multisig-one"] + b"\x00", "invalid multisig account width"),
    ],
)
def test_controller_reader_refuses_malformed_widths(canonical, message):
    with pytest.raises(AccountIdLayoutError, match=message):
        read_account_controller(canonical)


@pytest.mark.parametrize(
    ("canonical", "reason"),
    [
        (bytes((0x02,)), "truncated"),
        (bytes((0x02, 0x03)), "unknown-tag"),
        (bytes((0x02, 0x00, 0x01, 0x20)) + bytes(31), "truncated"),
        (bytes((0x02, 0x00, 0x01, 0x20)) + bytes(33), "trailing"),
        (bytes((0x02, 0x02, 0x01, 0x00, 0x20)) + bytes(32), "short-extended"),
        (CORPUS["multisig-one"][:-1], "truncated"),
        (CORPUS["multisig-one"] + b"\x00", "trailing"),
    ],
)
def test_controller_reader_names_each_layout_fault(canonical, reason):
    with pytest.raises(AccountIdLayoutError) as raised:
        read_account_controller(canonical)
    assert raised.value.reason == reason


class _CurveFault(Exception):
    pass


def _check_curve(curve):
    if curve == 0x63:
        raise _CurveFault(curve)


@pytest.mark.parametrize(
    ("canonical", "fault"),
    [
        # A curve fault comes before any missing byte after the curve.
        (bytes((0x02, 0x00, 0x63)), _CurveFault),
        (bytes((0x02, 0x00, 0x63, 0x20, 1, 2, 3)), _CurveFault),
        (bytes((0x02, 0x02, 0x63, 0x00, 0x20)) + bytes(32), _CurveFault),
        # Member 0's curve fault comes before member 1's missing bytes, and
        # member 0's missing bytes before member 1's curve.
        (bytes((0x0A, 0x01, 0x01, 0, 1, 0, 2, 0x63, 0, 1, 0, 1, 7, 0x01, 0x00)), _CurveFault),
        (bytes((0x0A, 0x01, 0x01, 0, 1, 0, 2, 0x01, 0, 1, 0, 9, 7)), AccountIdLayoutError),
    ],
)
def test_controller_walk_checks_each_curve_where_rust_does(canonical, fault):
    with pytest.raises(fault):
        read_account_controller_prefix(canonical, check_curve=_check_curve)


def test_controller_walk_leaves_trailing_bytes_to_the_caller():
    for name in ("single-01", "single-11", "multisig-mixed"):
        controller, end = read_account_controller_prefix(CORPUS[name] + b"\x00\x00")
        assert end == len(CORPUS[name])
        assert controller == read_account_controller(CORPUS[name])


def test_norito_decoder_reads_the_whole_input():
    encoded = encode_account_id_norito(CORPUS["single-01"])
    with pytest.raises(AccountIdLayoutError):
        decode_account_id_norito(encoded + b"\x00")
    with pytest.raises(AccountIdLayoutError):
        decode_account_id_norito(encoded[:-1])
    with pytest.raises(AccountIdLayoutError, match="unknown account controller"):
        decode_account_id_norito((2).to_bytes(4, "little") + encoded[4:])
    empty_key = (0).to_bytes(4, "little") + bytes((8,)) + bytes(8)
    with pytest.raises(AccountIdLayoutError, match="byte geometry"):
        decode_account_id_norito(empty_key)
    with pytest.raises(AccountIdLayoutError, match="unknown public-key algorithm tag"):
        decode_account_id_norito(encoded[:14] + b"\x0d" + encoded[15:])


def test_binding_and_curve_accessor_compare_the_whole_single_key():
    # AccountId::new(key) == account: the curve and every key byte, never a prefix.
    for curve, length in CURVE_KEY_LENGTHS.items():
        canonical = CORPUS[f"single-{curve:02x}"]
        key = _key(curve, length)
        assert single_key_account_curve(canonical) == curve
        assert account_id_binds_single_key(canonical, curve, key)
        assert not account_id_binds_single_key(canonical, curve, key[:-1])
        assert not account_id_binds_single_key(canonical, curve, key + b"\x00")
        assert not account_id_binds_single_key(canonical, curve, _key(curve, length, 1))
        other = next(c for c, n in CURVE_KEY_LENGTHS.items() if c != curve and n == length) if (
            sum(1 for n in CURVE_KEY_LENGTHS.values() if n == length) > 1
        ) else (0x01 if curve != 0x01 else 0x04)
        assert not account_id_binds_single_key(canonical, other, key)
    long_key = _key(0x0F, 300)
    assert account_id_binds_single_key(CORPUS["single-0f-long"], 0x0F, long_key)
    # A multisig account, malformed bytes and an unknown header bind no key.
    assert not account_id_binds_single_key(CORPUS["multisig-one"], 0x01, _key(0x01, 32, 1))
    assert not account_id_binds_single_key(CORPUS["single-01"][:-1], 0x01, _key(0x01, 31))
    assert not account_id_binds_single_key(b"\x07" + CORPUS["single-01"][1:], 0x01, _key(0x01, 32))
    with pytest.raises(AccountIdLayoutError, match="not single-key"):
        single_key_account_curve(CORPUS["multisig-one"])
