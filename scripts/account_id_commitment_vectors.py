#!/usr/bin/env python3
"""Generate or check `fixtures/account/id_commitment_vectors.json`.

Purpose
    The normative test vectors of `specs/account_id_commitment.md` section 10
    in a machine-readable form that the Rust data-model tests and the SDK
    suites consume. Every account ID is `header | curve_id | BLAKE2b-384`
    (50 bytes); this program computes the digests, the I105 literals and the
    expected parser outcomes from the specification text alone. It imports
    nothing from the repository and uses only the standard library.

Inputs
    Public keys come from RFC 8032 section 7.1 and from repository fixtures:
    `fixtures/account/ml_dsa_public_key.hex`,
    `fixtures/account/secp256k1_public_key.hex`,
    `fixtures/soranet_pq/pq_kat.json`, the `all-eleven-algorithms` policy of
    `fixtures/account/multisig_wire_v1.json` and
    `crates/iroha_aigis/tests/fixtures/empty-context.bin`. Each extracted key
    is pinned by its SHA-256, so a changed source fails instead of silently
    moving a normative vector.

Self-check
    Before producing anything the program re-encodes the 31 retired-layout
    encodings of `fixtures/account/address_vectors.json` and
    `fixtures/account/multisig_wire_v1.json` (21 I105 literals and 10
    controller payloads) with its own I105 codec and controller-payload
    encoder, which checks both against fixtures written by the Rust codec.

Modes
    (default)   write the fixture
    --check     regenerate in memory and require the committed fixture to be
                byte-identical and every section 10 value of the
                specification to equal the generated one; exit 1 on drift
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = Path("fixtures/account/id_commitment_vectors.json")
SPEC = Path("specs/account_id_commitment.md")
SCHEMA = "iroha.account.id-commitment-vectors.v1"
FORMAT_VERSION = 1

PERSON = b"iroha:acct:id:v1"  # BLAKE2b personalization: exactly 16 bytes
DIGEST_LEN = 48
ID_LEN = 2 + DIGEST_LEN

HEADER_SINGLE = 0x04  # version 0, class 0, norm_version 2, ext 0
HEADER_MULTISIG = 0x0C  # version 0, class 1, norm_version 2, ext 0
HEADER_PROTOCOL = 0x14  # version 0, class 2, norm_version 2, ext 0
CLASS_NAMES = {0: "single", 1: "multisig", 2: "protocol"}

CHAIN_DISCRIMINANTS = {"sora": 0x02F1, "test": 0x0171}

# Section 3.2: account curve identifier, `PublicKey` wire tag and key payload
# length range, by canonical algorithm name. Curve identifiers are never wire tags.
ALGORITHMS: Tuple[Tuple[str, int, int, int, int], ...] = (
    ("ed25519", 0x01, 0, 32, 32),
    ("ml-dsa", 0x02, 4, 1952, 1952),
    ("bls_normal", 0x03, 2, 48, 48),
    ("secp256k1", 0x04, 1, 33, 33),
    ("bls_small", 0x05, 3, 96, 96),
    ("gost3410-2012-256-paramset-a", 0x0A, 5, 64, 64),
    ("gost3410-2012-256-paramset-b", 0x0B, 6, 64, 64),
    ("gost3410-2012-256-paramset-c", 0x0C, 7, 64, 64),
    ("gost3410-2012-512-paramset-a", 0x0D, 8, 128, 128),
    ("gost3410-2012-512-paramset-b", 0x0E, 9, 128, 128),
    ("sm2", 0x0F, 10, 67, 8258),
    ("ml-dsa-87", 0x10, 11, 2592, 2592),
    ("aigis-sig2-sm3", 0x11, 12, 1312, 1312),
)
CURVE = {name: curve for name, curve, _, _, _ in ALGORITHMS}
WIRE_TAG = {name: tag for name, _, tag, _, _ in ALGORITHMS}

BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
KANA = "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ"
SYMBOLS = BASE58 + KANA
SYMBOL_INDEX = {symbol: index for index, symbol in enumerate(SYMBOLS)}
CHECKSUM_LEN = 6
BECH32M_CONST = 0x2BC830A3
BECH32_CONST = 1
BECH32_GENERATOR = (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)

# QR byte-mode capacity at error-correction level M, versions 1 to 40.
QR_M_BYTES = (
    14, 26, 42, 62, 84, 106, 122, 152, 180, 213, 251, 287, 331, 362, 412, 450,
    504, 560, 624, 666, 711, 779, 857, 911, 997, 1059, 1125, 1190, 1264, 1370,
    1452, 1538, 1628, 1722, 1809, 1911, 1989, 2099, 2213, 2331,
)

RFC8032_TEST1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
RFC8032_TEST2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
RFC8032_TEST3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"

# SHA-256 of every key read from a repository file (section 10 inputs).
INPUT_SHA256 = {
    "ml_dsa_public_key.hex": "bd77d770653f4b11b363bf4861af46f1f65ed51850e32e44f29ff0ceba2c48bc",
    "secp256k1_public_key.hex": "050700609aef28c29ec1d2e206158810924e848a3aa6add73b2fc22ef0e2e700",
    "pq_kat.json mldsa65": "a6677c7b39122971f5c0929ebcc5d66526b42eb85b8bb3fb859e4a15266e0a05",
    "pq_kat.json mldsa87": "77e9c8d6540866ae0a90899bea40e7b108d8ae85987975d6381066e1a7eb7fc4",
    "multisig_wire_v1.json all-eleven-algorithms ml-dsa": "98f6ee44f9d774bf634a21e6e5290baa46bf2e7380773f1db387b2748df89164",
    "multisig_wire_v1.json all-eleven-algorithms sm2 point": "70ad879fa9a1aea6161f674b5a70b9d42dfa9d3c97617f71974ac7ecb12b792c",
    "empty-context.bin aigis-sig2-sm3": "07716ac15f4b1280dbfe284be10a44fd40ed4ce896c2d8366680f2ed9bedf45b",
}

SPEC_PROVENANCE = "specs/account_id_commitment.md section 10"


class VectorError(RuntimeError):
    """A drifted fixture, a changed input or a disagreement with the specification."""


class IdError(Exception):
    """A parser rejection, carrying the stable `ERR_*` code of section 2.3."""

    def __init__(self, code: str) -> None:
        super().__init__(code)
        self.code = code


# ---- integers --------------------------------------------------------------


def u16(value: int) -> bytes:
    return value.to_bytes(2, "big")


def u64(value: int) -> bytes:
    return value.to_bytes(8, "big")


# ---- commitment function (section 3) ---------------------------------------


def commitment_digest(preimage: bytes, size: int = DIGEST_LEN) -> bytes:
    """Unkeyed BLAKE2b with zero salt and the account personalization."""

    return hashlib.blake2b(preimage, digest_size=size, person=PERSON).digest()


def single_payload(curve_id: int, key: bytes) -> bytes:
    """Existing single-key controller payload (`0x00` short form, `0x02` long form)."""

    if len(key) <= 255:
        return bytes([0x00, curve_id, len(key)]) + key
    return bytes([0x02, curve_id]) + u16(len(key)) + key


def canonical_members(members: Sequence[Tuple[str, int, bytes]]) -> List[Tuple[str, int, bytes]]:
    """`MultisigPolicy` order: algorithm name in ASCII bytes, then key bytes."""

    return sorted(members, key=lambda member: (member[0].encode("ascii"), member[2]))


def multisig_payload(threshold: int, members: Sequence[Tuple[str, int, bytes]]) -> bytes:
    """Existing multisig controller payload over members in the given order."""

    out = bytes([0x01, 0x01]) + u16(threshold) + u16(len(members))
    for algorithm, weight, key in members:
        out += bytes([CURVE[algorithm]]) + u16(weight) + u16(len(key)) + key
    return out


def single_id(curve_id: int, key: bytes) -> Tuple[bytes, bytes]:
    preimage = bytes([HEADER_SINGLE]) + single_payload(curve_id, key)
    return preimage, bytes([HEADER_SINGLE, curve_id]) + commitment_digest(preimage)


def multisig_id(threshold: int, members: Sequence[Tuple[str, int, bytes]]) -> Tuple[bytes, bytes]:
    preimage = bytes([HEADER_MULTISIG]) + multisig_payload(threshold, members)
    return preimage, bytes([HEADER_MULTISIG, 0x00]) + commitment_digest(preimage)


def protocol_id(domain: bytes, fields: Sequence[bytes]) -> Tuple[bytes, bytes]:
    preimage = bytes([HEADER_PROTOCOL]) + u64(len(domain)) + domain + u64(len(fields))
    for field in fields:
        preimage += u64(len(field)) + field
    return preimage, bytes([HEADER_PROTOCOL, 0x00]) + commitment_digest(preimage)


# ---- binary parser (section 2.3) -------------------------------------------


def parse_id(data: bytes) -> Dict[str, Any]:
    """Accept exactly one ID; the digest is opaque and no algorithm registry is read."""

    if not data:
        raise IdError("ERR_INVALID_LENGTH")
    header = data[0]
    ext, norm_version, address_class, version = header & 1, (header >> 1) & 3, (header >> 3) & 3, header >> 5
    if ext:
        raise IdError("ERR_UNEXPECTED_EXTENSION_FLAG")
    if address_class == 3:
        raise IdError("ERR_UNKNOWN_ADDRESS_CLASS")
    if version != 0:
        raise IdError("ERR_INVALID_HEADER_VERSION")
    if norm_version != 2:
        raise IdError("ERR_INVALID_NORM_VERSION")
    if len(data) != ID_LEN:
        raise IdError("ERR_INVALID_LENGTH")
    curve_id = data[1]
    if (address_class == 0) == (curve_id == 0):
        raise IdError("ERR_INVALID_CURVE_BYTE")
    return {"class": CLASS_NAMES[address_class], "curve_id": curve_id}


# ---- I105 text codec (section 2.4) -----------------------------------------


def _polymod(values: Sequence[int]) -> int:
    checksum = 1
    for value in values:
        top = checksum >> 25
        checksum = ((checksum & 0x1FFFFFF) << 5) ^ value
        for index, generator in enumerate(BECH32_GENERATOR):
            if (top >> index) & 1:
                checksum ^= generator
    return checksum


def _five_bit_groups(data: bytes) -> List[int]:
    accumulator, bits, out = 0, 0, []
    for byte in data:
        accumulator = (accumulator << 8) | byte
        bits += 8
        while bits >= 5:
            bits -= 5
            out.append((accumulator >> bits) & 31)
            accumulator &= (1 << bits) - 1
    if bits:
        out.append((accumulator << (5 - bits)) & 31)
    return out


def i105_checksum(data: bytes, constant: int = BECH32M_CONST) -> List[int]:
    hrp = "snx"
    expanded = [ord(c) >> 5 for c in hrp] + [0] + [ord(c) & 31 for c in hrp]
    residue = _polymod(expanded + _five_bit_groups(data) + [0] * CHECKSUM_LEN) ^ constant
    return [(residue >> (5 * (CHECKSUM_LEN - 1 - index))) & 31 for index in range(CHECKSUM_LEN)]


def _base105_digits(data: bytes) -> List[int]:
    zeros = len(data) - len(data.lstrip(b"\0"))
    number, digits = int.from_bytes(data, "big"), []
    while number:
        number, remainder = divmod(number, 105)
        digits.append(remainder)
    return [0] * zeros + digits[::-1]


def i105_encode(data: bytes, sentinel: str = "sora", constant: int = BECH32M_CONST) -> str:
    digits = _base105_digits(data) + i105_checksum(data, constant)
    return sentinel + "".join(SYMBOLS[digit] for digit in digits)


def i105_decode(literal: str, sentinel: str = "sora") -> bytes:
    """Decode a literal for the given sentinel and run the binary parser on its bytes.

    Only the codes the section 10 vectors exercise are modelled; any other
    malformed text is a usage error of this tool.
    """

    if not literal.startswith(sentinel):
        raise ValueError(f"literal does not start with {sentinel!r}")
    digits = [SYMBOL_INDEX[symbol] for symbol in literal[len(sentinel):]]
    if len(digits) <= CHECKSUM_LEN:
        raise ValueError("literal too short")
    body, checksum = digits[:-CHECKSUM_LEN], digits[-CHECKSUM_LEN:]
    zeros = len(body) - len(list(_drop_leading_zeros(body)))
    number = 0
    for digit in body[zeros:]:
        number = number * 105 + digit
    data = b"\0" * zeros + (number.to_bytes((number.bit_length() + 7) // 8, "big") if number else b"")
    if i105_checksum(data) != checksum:
        raise IdError("ERR_CHECKSUM_MISMATCH")
    parse_id(data)
    return data


def canonical_hex_decode(text: str) -> bytes:
    """Decode the canonical hex form (`0x` and lowercase hex pairs), then run the parser."""

    digits = text[2:] if text.startswith("0x") else None
    if digits is None or len(digits) % 2 or any(c not in "0123456789abcdef" for c in digits):
        raise IdError("ERR_INVALID_HEX_ADDRESS")
    data = bytes.fromhex(digits)
    parse_id(data)
    return data


def _drop_leading_zeros(digits: Sequence[int]):
    started = False
    for digit in digits:
        if digit or started:
            started = True
            yield digit


def qr_version_m(byte_len: int) -> int:
    for version, capacity in enumerate(QR_M_BYTES, 1):
        if byte_len <= capacity:
            return version
    raise VectorError(f"{byte_len} bytes exceed QR version 40 at level M")


# ---- inputs ----------------------------------------------------------------


def _pinned(label: str, key: bytes) -> bytes:
    digest = hashlib.sha256(key).hexdigest()
    if INPUT_SHA256[label] != digest:
        raise VectorError(f"input {label} changed: SHA-256 {digest}, pinned {INPUT_SHA256[label]}")
    return key


def load_inputs(root: Path) -> Dict[str, bytes]:
    """Read and pin every key that section 10 takes from repository files."""

    account = root / "fixtures/account"
    kat = json.loads((root / "fixtures/soranet_pq/pq_kat.json").read_text(encoding="utf-8"))["mldsa"]
    wire = json.loads((account / "multisig_wire_v1.json").read_text(encoding="utf-8"))
    eleven = next(case for case in wire["positive"] if case["name"] == "all-eleven-algorithms")
    eleven_members = {member["algorithm"]: member for member in eleven["policy"]["members"]}
    sm2_member = bytes.fromhex(eleven_members["sm2"]["public_key_hex"])
    inputs = {
        "ed25519_test1": bytes.fromhex(RFC8032_TEST1),
        "ed25519_test2": bytes.fromhex(RFC8032_TEST2),
        "ed25519_test3": bytes.fromhex(RFC8032_TEST3),
        "ml_dsa_65_account": _pinned(
            "ml_dsa_public_key.hex",
            bytes.fromhex((account / "ml_dsa_public_key.hex").read_text(encoding="utf-8").strip()),
        ),
        "secp256k1_account": _pinned(
            "secp256k1_public_key.hex",
            bytes.fromhex((account / "secp256k1_public_key.hex").read_text(encoding="utf-8").strip()),
        ),
        "ml_dsa_65_kat": _pinned(
            "pq_kat.json mldsa65",
            bytes.fromhex(next(entry for entry in kat if entry["suite"] == "mldsa65")["pk"]),
        ),
        "ml_dsa_87_kat": _pinned(
            "pq_kat.json mldsa87",
            bytes.fromhex(next(entry for entry in kat if entry["suite"] == "mldsa87")["pk"]),
        ),
        "ml_dsa_65_wire": _pinned(
            "multisig_wire_v1.json all-eleven-algorithms ml-dsa",
            bytes.fromhex(eleven_members["ml-dsa"]["public_key_hex"]),
        ),
        "sm2_point": _pinned("multisig_wire_v1.json all-eleven-algorithms sm2 point", sm2_member[-65:]),
        "aigis": _pinned(
            "empty-context.bin aigis-sig2-sm3",
            (root / "crates/iroha_aigis/tests/fixtures/empty-context.bin").read_bytes()[:1312],
        ),
    }
    if inputs["sm2_point"][0] != 0x04:
        raise VectorError("SM2 point is not an uncompressed SEC1 point")
    return inputs


def retired_layout_self_check(root: Path, inputs: Dict[str, bytes]) -> int:
    """Re-encode the retired-layout fixtures written by the Rust codec.

    TODO(account-id cutover): `address_vectors.json` (format version 2) and
    `multisig_wire_v1.json` are regenerated at the cutover; this check then
    moves to the controller payloads and I105 literals of the regenerated
    files.
    """

    account = root / "fixtures/account"
    count = 0
    addresses = json.loads((account / "address_vectors.json").read_text(encoding="utf-8"))
    for case in addresses["cases"]["positive"]:
        raw = bytes.fromhex(case["encodings"]["canonical_hex"][2:])
        if i105_encode(raw) != case["encodings"]["i105"]["string"]:
            raise VectorError(f"retired I105 literal differs: {case['case_id']}")
        count += 1
        controller = case["controller"]
        if controller["kind"] == "single":
            expected = bytes([0x02]) + single_payload(CURVE[controller["curve"]], bytes.fromhex(controller["public_key_hex"]))
        else:
            members = [(m["curve"], m["weight"], bytes.fromhex(m["public_key_hex"])) for m in controller["members"]]
            expected = bytes([0x0A]) + multisig_payload(controller["threshold"], canonical_members(members))
        if raw != expected:
            raise VectorError(f"retired controller payload differs: {case['case_id']}")
        count += 1
    wire = json.loads((account / "multisig_wire_v1.json").read_text(encoding="utf-8"))
    for case in wire["positive"]:
        raw = bytes.fromhex(case["canonical_address_hex"])
        if i105_encode(raw) != case["i105"]:
            raise VectorError(f"retired I105 literal differs: {case['name']}")
        count += 1
        policy = case.get("policy")
        if policy:
            members = [(m["algorithm"], m["weight"], bytes.fromhex(m["public_key_hex"])) for m in policy["members"]]
            if raw[1:] != multisig_payload(policy["threshold"], canonical_members(members)):
                raise VectorError(f"retired multisig payload differs: {case['name']}")
            count += 1
        if case["name"] == "ml-dsa" and raw[5:] != inputs["ml_dsa_65_wire"]:
            raise VectorError("the ml-dsa case and the all-eleven-algorithms ml-dsa member differ")
        if case["name"] == "sm2" and raw[-65:] != inputs["sm2_point"]:
            raise VectorError("the sm2 case and the all-eleven-algorithms sm2 point differ")
    return count


# ---- vectors ---------------------------------------------------------------


def _literals(identifier: bytes) -> Dict[str, Any]:
    sora = i105_encode(identifier, "sora")
    utf8 = len(sora.encode("utf-8"))
    return {
        "id_hex": identifier.hex(),
        "canonical_hex": "0x" + identifier.hex(),
        "i105": {sentinel: i105_encode(identifier, sentinel) for sentinel in CHAIN_DISCRIMINANTS},
        "i105_chars": len(sora),
        "i105_utf8_bytes": utf8,
        "qr_version_m": qr_version_m(utf8),
    }


def _preimage(preimage: bytes) -> Dict[str, Any]:
    return {
        "preimage_hex": preimage.hex(),
        "preimage_len": len(preimage),
        "preimage_blake2b256_hex": hashlib.blake2b(preimage, digest_size=32).hexdigest(),
    }


def _single_case(case_id: str, name: str, algorithm: str, key: bytes, source: str) -> Dict[str, Any]:
    preimage, identifier = single_id(CURVE[algorithm], key)
    case = {
        "case_id": case_id,
        "name": name,
        "class": "single",
        "controller": {
            "kind": "single",
            "algorithm": algorithm,
            "curve_id": CURVE[algorithm],
            "public_key_wire_tag": WIRE_TAG[algorithm],
            "public_key_hex": key.hex(),
            "public_key_source": source,
        },
    }
    case.update(_preimage(preimage))
    case.update(_literals(identifier))
    return case


def _multisig_case(
    case_id: str, name: str, threshold: int, members: Sequence[Tuple[str, int, bytes, str]]
) -> Dict[str, Any]:
    sources = {(algorithm, key): source for algorithm, _, key, source in members}
    ordered = canonical_members([(algorithm, weight, key) for algorithm, weight, key, _ in members])
    preimage, identifier = multisig_id(threshold, ordered)
    case = {
        "case_id": case_id,
        "name": name,
        "class": "multisig",
        "controller": {
            "kind": "multisig",
            "version": 1,
            "threshold": threshold,
            "members": [
                {
                    "algorithm": algorithm,
                    "curve_id": CURVE[algorithm],
                    "public_key_wire_tag": WIRE_TAG[algorithm],
                    "weight": weight,
                    "public_key_hex": key.hex(),
                    "public_key_source": sources[(algorithm, key)],
                }
                for algorithm, weight, key in ordered
            ],
        },
    }
    case.update(_preimage(preimage))
    case.update(_literals(identifier))
    return case


def positive_vectors(inputs: Dict[str, bytes]) -> List[Dict[str, Any]]:
    test1, test2, test3 = inputs["ed25519_test1"], inputs["ed25519_test2"], inputs["ed25519_test3"]
    acct65, kat65, kat87 = inputs["ml_dsa_65_account"], inputs["ml_dsa_65_kat"], inputs["ml_dsa_87_kat"]
    wire65 = inputs["ml_dsa_65_wire"]
    src_test = "RFC 8032 section 7.1 TEST {}".format
    src_acct65 = "fixtures/account/ml_dsa_public_key.hex"
    src_kat87 = "fixtures/soranet_pq/pq_kat.json mldsa87 pk"
    cases = [
        _single_case("V1", "single-ed25519", "ed25519", test1, src_test(1)),
        _single_case("V2", "single-secp256k1", "secp256k1", inputs["secp256k1_account"],
                     "fixtures/account/secp256k1_public_key.hex"),
        _single_case("V3", "single-ml-dsa-65", "ml-dsa", acct65, src_acct65),
        _single_case("V4", "single-ml-dsa-87", "ml-dsa-87", kat87, src_kat87),
        _multisig_case("V5", "multisig-2-of-3-ed25519", 2, [
            ("ed25519", 1, test1, src_test(1)),
            ("ed25519", 1, test2, src_test(2)),
            ("ed25519", 1, test3, src_test(3)),
        ]),
        _multisig_case("V6", "multisig-2-of-3-ml-dsa-65", 2, [
            ("ml-dsa", 1, acct65, src_acct65),
            ("ml-dsa", 1, wire65, "fixtures/account/multisig_wire_v1.json ml-dsa case"),
            ("ml-dsa", 1, kat65, "fixtures/soranet_pq/pq_kat.json mldsa65 pk"),
        ]),
    ]
    domain, fields = b"iroha:test:protocol-account:v1", [b"alpha", b"beta"]
    preimage, identifier = protocol_id(domain, fields)
    protocol = {
        "case_id": "V7",
        "name": "protocol-test-domain",
        "class": "protocol",
        "protocol": {
            "domain_ascii": domain.decode("ascii"),
            "domain_hex": domain.hex(),
            "fields_hex": [field.hex() for field in fields],
        },
    }
    protocol.update(_preimage(preimage))
    protocol.update(_literals(identifier))
    cases.append(protocol)
    cases.append(_multisig_case("V8", "multisig-threshold-3-mixed-algorithms", 3, [
        ("ml-dsa-87", 2, kat87, src_kat87),
        ("ml-dsa", 1, acct65, src_acct65),
        ("ed25519", 1, test1, src_test(1)),
        ("aigis-sig2-sm3", 1, inputs["aigis"],
         "crates/iroha_aigis/tests/fixtures/empty-context.bin bytes 0..1312"),
    ]))
    for case_id, distinguishing in (("V9", 188), ("V10", 189)):
        payload = u16(distinguishing) + b"a" * distinguishing + inputs["sm2_point"]
        cases.append(_single_case(
            case_id, f"single-sm2-distid-{distinguishing}", "sm2", payload,
            f"u16 {distinguishing} | {distinguishing} ASCII 'a' | SEC1 point of the multisig_wire_v1.json sm2 case",
        ))
    return cases


def _by_id(cases: Sequence[Dict[str, Any]]) -> Dict[str, Dict[str, Any]]:
    return {case["case_id"]: case for case in cases}


def _bytes_case(case_id: str, data: bytes, expected: str, note: str) -> Dict[str, Any]:
    return {"case_id": case_id, "layer": "id_bytes", "input_hex": data.hex(),
            "outcome": "error", "expected_error": expected, "note": note}


def _parses_case(case_id: str, data: bytes, note: str) -> Dict[str, Any]:
    return {"case_id": case_id, "layer": "id_bytes", "input_hex": data.hex(),
            "outcome": "parses", "parsed": parse_id(data), "note": note}


def _admission(case_id: str, authority: str, witness: Dict[str, Any], bundle: str,
               step: str, error: str, note: str, **extra: Any) -> Dict[str, Any]:
    case = {"case_id": case_id, "layer": "admission", "authority": authority, "witness": witness,
            "multisig_signatures": bundle, "expected_step": step, "expected_error": error, "note": note}
    case.update(extra)
    return case


def negative_vectors(inputs: Dict[str, bytes], positives: Sequence[Dict[str, Any]]) -> List[Dict[str, Any]]:
    cases = _by_id(positives)
    v1, v5 = bytes.fromhex(cases["V1"]["id_hex"]), bytes.fromhex(cases["V5"]["id_hex"])
    retired_v1 = bytes([0x02]) + single_payload(CURVE["ed25519"], inputs["ed25519_test1"])
    n12 = single_id(WIRE_TAG["ed25519"], inputs["ed25519_test1"])[1]
    n13 = single_id(WIRE_TAG["ml-dsa"], inputs["ml_dsa_65_account"])[1]
    n14 = single_id(WIRE_TAG["secp256k1"], inputs["secp256k1_account"])[1]
    v8 = cases["V8"]["controller"]
    keys = {member["algorithm"]: bytes.fromhex(member["public_key_hex"]) for member in v8["members"]}
    weights = {member["algorithm"]: member["weight"] for member in v8["members"]}
    wire_order = sorted(keys, key=lambda algorithm: WIRE_TAG[algorithm])
    n15 = multisig_id(v8["threshold"], [(a, weights[a], keys[a]) for a in wire_order])[1]
    out = [
        _bytes_case("N1", b"", "ERR_INVALID_LENGTH", "empty input"),
        _bytes_case("N2a", v1[:-1], "ERR_INVALID_LENGTH", "V1 without its last byte (49 bytes)"),
        _bytes_case("N2b", v1 + b"\0", "ERR_INVALID_LENGTH", "V1 with a zero byte appended (51 bytes)"),
        _bytes_case("N3", bytes([0x05]) + v1[1:], "ERR_UNEXPECTED_EXTENSION_FLAG", "header 0x05: ext set"),
        _bytes_case("N4", bytes([0x06]) + v1[1:], "ERR_INVALID_NORM_VERSION", "header 0x06: norm_version 3"),
        _bytes_case("N5", bytes([0x24]) + v1[1:], "ERR_INVALID_HEADER_VERSION", "header 0x24: version 1"),
        _bytes_case("N6", bytes([0x1C]) + v1[1:], "ERR_UNKNOWN_ADDRESS_CLASS", "header 0x1C: class 3"),
        {"case_id": "N7", "layer": "i105", "input": i105_encode(retired_v1), "chain_discriminant":
         CHAIN_DISCRIMINANTS["sora"], "outcome": "error", "expected_error": "ERR_INVALID_NORM_VERSION",
         "note": "V1's key in the retired embedded layout (header 0x02)"},
        _bytes_case("N8", v1[:1] + b"\x00" + v1[2:], "ERR_INVALID_CURVE_BYTE",
                    "single key with the reserved curve byte 0x00"),
        _bytes_case("N9", v5[:1] + b"\x01" + v5[2:], "ERR_INVALID_CURVE_BYTE",
                    "multisig with a non-zero curve byte"),
        _parses_case("N10", v1[:1] + b"\x06" + v1[2:],
                     "unassigned curve 0x06 parses; implicit receive and registration refuse it with "
                     "AccountAdmissionError::UnassignedCurve; no witness binds it (W4)"),
        {"case_id": "N11", "layer": "i105", "input": i105_encode(v1, "sora", BECH32_CONST),
         "chain_discriminant": CHAIN_DISCRIMINANTS["sora"], "outcome": "error",
         "expected_error": "ERR_CHECKSUM_MISMATCH",
         "note": "V1 with the plain Bech32 checksum (constant 1) in place of Bech32m"},
        _bytes_case("N12", n12, "ERR_INVALID_CURVE_BYTE",
                    "wire tag as curve: the V1 key hashed with curve byte 0x00 (Ed25519's wire tag)"),
        dict(_parses_case("N13", n13, "wire tag as curve: the V3 key hashed with curve 0x04 "
                                      "(ML-DSA-65's wire tag, secp256k1's curve); parses as a secp256k1 ID"),
             admission=_admission("N13", "N13", {"kind": "single", "key_from": "V3"}, "absent",
                                  "W4", "AuthorityWitnessMismatch", "the V3 key does not bind this ID")),
        dict(_parses_case("N14", n14, "wire tag as curve: the V2 key hashed with curve 0x01 "
                                      "(secp256k1's wire tag, Ed25519's curve); parses as an Ed25519 ID"),
             admission=_admission("N14", "N14", {"kind": "single", "key_from": "V2"}, "absent",
                                  "W4", "AuthorityWitnessMismatch", "the V2 key does not bind this ID")),
        _admission("N15", "V8", {"kind": "multisig", "members_from": "V8", "member_order": wire_order},
                   "present", "W3", "MalformedAuthorityWitness",
                   "V8's members in wire-tag order; the commitment over that order must never be produced",
                   forbidden_id_hex=n15.hex()),
        _admission("N16", "V7", {"kind": "single", "key_from": "V1"}, "absent", "W1", "ProtocolAuthority",
                   "protocol authority; W1 precedes every witness check, so the witness is immaterial"),
        _admission("N17", "V1", {"kind": "multisig", "members_from": "V5"}, "absent", "W2",
                   "AuthorityWitnessMismatch", "single-key authority with a multisig witness"),
        _admission("N18", "V1", {"kind": "single", "key_from": "V1"}, "one_entry", "W2b",
                   "UnexpectedMultisigSignatures",
                   "bundle on a single-key transaction; refused on every path before any signature check",
                   paths=["ordinary", "single_ed25519_fast_path", "batch_ed25519_precheck"]),
        _admission("N19", "V5", {"kind": "multisig", "members_from": "V5"}, "absent", "W2b",
                   "MissingMultisigSignatures", "multisig authority without a bundle"),
        _admission("N20", "V1", {"kind": "single", "algorithm": "ed25519", "public_key_hex": RFC8032_TEST2},
                   "absent", "W4", "AuthorityWitnessMismatch",
                   "witness is the RFC 8032 TEST 2 key; refused before any signature check"),
        {"case_id": "N21", "layer": "hex", "input": "0x" + v1.hex().upper(), "outcome": "error",
         "expected_error": "ERR_INVALID_HEX_ADDRESS",
         "note": "V1's canonical hex with uppercase digits; only 0x and lowercase hex are canonical"},
    ]
    for case in out:
        if case["layer"] == "id_bytes":
            data = bytes.fromhex(case["input_hex"])
            try:
                outcome: Dict[str, Any] = {"outcome": "parses", "parsed": parse_id(data)}
            except IdError as error:
                outcome = {"outcome": "error", "expected_error": error.code}
            if any(case.get(key) != value for key, value in outcome.items()):
                raise VectorError(f"{case['case_id']}: parser gives {outcome}")
        elif case["layer"] in ("i105", "hex"):
            decode = i105_decode if case["layer"] == "i105" else canonical_hex_decode
            try:
                decode(case["input"])
                raise VectorError(f"{case['case_id']}: literal decodes")
            except IdError as error:
                if error.code != case["expected_error"]:
                    raise VectorError(f"{case['case_id']}: decoder gives {error.code}") from None
    return out


def build_fixture(root: Path) -> Tuple[Dict[str, Any], int]:
    inputs = load_inputs(root)
    reproduced = retired_layout_self_check(root, inputs)
    positives = positive_vectors(inputs)
    for case in positives:
        identifier = bytes.fromhex(case["id_hex"])
        if parse_id(identifier) != {"class": case["class"], "curve_id": identifier[1]}:
            raise VectorError(f"{case['case_id']} does not parse as its class")
        if i105_decode(case["i105"]["sora"]) != identifier:
            raise VectorError(f"{case['case_id']} literal does not round-trip")
    fixture = {
        "schema": SCHEMA,
        "format_version": FORMAT_VERSION,
        "specification": SPEC_PROVENANCE,
        "generator": "scripts/account_id_commitment_vectors.py",
        "conventions": {
            "hex": "lowercase, no prefix; canonical_hex is the 0x form of section 2.4",
            "members": "multisig members are listed in MultisigPolicy canonical order",
            "references": "authority, key_from and members_from name a case_id; an authority that "
                          "names its own negative case means that case's input_hex",
            "layers": "id_bytes: section 2.3 parser; i105: section 2.4 decoder for chain_discriminant, "
                      "then the parser; hex: section 2.4 canonical hex decoder, then the parser; "
                      "admission: section 5.3 steps",
        },
        "commitment": {
            "function": "blake2b",
            "digest_len": DIGEST_LEN,
            "key_len": 0,
            "salt_hex": "00" * 16,
            "personalization_ascii": PERSON.decode("ascii"),
            "personalization_hex": PERSON.hex(),
            "check_values": [
                {"input_hex": b"abc".hex(), "digest_len": DIGEST_LEN,
                 "digest_hex": commitment_digest(b"abc").hex(), "note": "the account commitment digest"},
                {"input_hex": b"abc".hex(), "digest_len": 32,
                 "digest_hex": commitment_digest(b"abc", 32).hex(),
                 "note": "32-byte output with the same personalization; must never appear"},
            ],
        },
        "layout": {
            "id_len": ID_LEN,
            "headers": {"single": HEADER_SINGLE, "multisig": HEADER_MULTISIG, "protocol": HEADER_PROTOCOL},
            "chain_discriminants": CHAIN_DISCRIMINANTS,
        },
        "algorithms": [
            {"algorithm": name, "curve_id": curve, "public_key_wire_tag": tag,
             "key_payload_min_len": low, "key_payload_max_len": high}
            for name, curve, tag, low, high in ALGORITHMS
        ],
        "positive": positives,
        "negative": negative_vectors(inputs, positives),
    }
    return fixture, reproduced


def render(fixture: Dict[str, Any]) -> str:
    """Canonical JSON text: sorted keys, two-space indent, UTF-8, final newline."""

    return json.dumps(fixture, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


# ---- specification cross-check ---------------------------------------------


BUNDLE_PHRASES = {"absent": "no bundle", "present": "with a bundle", "one_entry": "a one-entry bundle"}


def _admission_row_phrases(case: Dict[str, Any]) -> List[str]:
    """What a section 10 admission row must say: witness, bundle, step and error."""

    witness = case["witness"]
    if "key_from" in witness:
        source = "its own key" if witness["key_from"] == case["authority"] else f"{witness['key_from']}'s key"
    elif "members_from" in witness:
        noun = "members" if "member_order" in witness else "policy"
        source = f"{witness['members_from']}'s {noun}"
    elif witness.get("public_key_hex") == RFC8032_TEST2:
        source = "RFC 8032 TEST 2 key"
    else:
        raise VectorError(f"{case['case_id']}: no section 10 phrase for witness {witness}")
    return [source, BUNDLE_PHRASES[case["multisig_signatures"]], case["expected_step"],
            f"`{case['expected_error']}`"]


def spec_mismatches(spec_text: str, fixture: Dict[str, Any]) -> List[str]:
    """Every section 10 and section 3.2 value that differs from the generated fixture."""

    section = spec_text.split("## 10. Test vectors", 1)[1].split("## 11. Open items", 1)[0]
    problems: List[str] = []

    def expect(snippet: str, what: str) -> None:
        if snippet not in section:
            problems.append(f"section 10 lacks {what}: {snippet[:120]}")

    for check in fixture["commitment"]["check_values"]:
        expect(f"`{check['digest_hex']}`", f"check value ({check['digest_len']} bytes)")
    for case in fixture["positive"]:
        label = case["case_id"]
        expect(f"- ID: `{case['id_hex']}`", f"{label} ID")
        expect(
            f"I105: `{case['i105']['sora']}` ({case['i105_utf8_bytes']} bytes, version {case['qr_version_m']})",
            f"{label} literal",
        )
        if case["preimage_len"] <= 128:
            expect(f"`{case['preimage_hex']}`", f"{label} preimage")
        else:
            expect(f"`{case['preimage_blake2b256_hex']}`", f"{label} preimage BLAKE2b-256")
    v1 = fixture["positive"][0]
    expect(f"`{v1['i105']['test']}`", "V1 test-sentinel literal")
    for case in fixture["negative"]:
        if case["case_id"] in ("N7", "N11", "N21"):
            expect(f"`{case['input']}`", f"{case['case_id']} literal")
        if case["case_id"] in ("N12", "N13", "N14"):
            expect(f"`{case['input_hex']}`", f"{case['case_id']} ID")
        if case["case_id"] == "N15":
            expect(f"`{case['forbidden_id_hex']}`", "N15 forbidden commitment")
        expected = case.get("expected_error")
        row_match = re.search(r"^\| " + re.escape(case["case_id"][:3].rstrip("ab")) + r" \|.*$", section, re.M)
        row = row_match.group(0) if row_match else ""
        if case["layer"] != "admission" and expected and f"`{expected}`" not in row:
            problems.append(f"section 10 row {case['case_id']} does not name {expected}")
        if case["case_id"] == "N2b" and f"(`0x{case['input_hex'][-2:]}`) appended" not in row:
            problems.append("section 10 row N2 does not name the appended byte")
        if case["layer"] == "admission":
            for phrase in _admission_row_phrases(case):
                if phrase not in row:
                    problems.append(f"section 10 row {case['case_id']} does not state {phrase!r}")
    table = spec_text.split("### 3.2 Preimages", 1)[1].split("### 3.3", 1)[0]
    rows = re.findall(r"^\| `([a-z0-9_-]+)`[^|]*\| `0x([0-9A-F]{2})` \| (\d+) \|", table, re.M)
    if {name: (int(curve, 16), int(tag)) for name, curve, tag in rows} != {
        name: (curve, tag) for name, curve, tag, _, _ in ALGORITHMS
    }:
        problems.append("section 3.2 curve and wire-tag table differs from ALGORITHMS")
    return problems


# ---- command line ----------------------------------------------------------


def run(root: Path, check: bool) -> str:
    fixture, reproduced = build_fixture(root)
    text = render(fixture)
    problems = spec_mismatches((root / SPEC).read_text(encoding="utf-8"), fixture)
    if problems:
        raise VectorError("; ".join(problems))
    target = root / FIXTURE
    if check:
        if not target.is_file() or target.read_text(encoding="utf-8") != text:
            raise VectorError(f"{FIXTURE} is stale; rerun without --check")
        return (f"{FIXTURE} matches: {len(fixture['positive'])} positive and "
                f"{len(fixture['negative'])} negative vectors, section 10 agrees, "
                f"{reproduced} retired-layout encodings reproduced")
    target.write_text(text, encoding="utf-8")
    return f"wrote {FIXTURE} ({reproduced} retired-layout encodings reproduced)"


def main(arguments: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare instead of writing")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root (default: this checkout)")
    parsed = parser.parse_args(arguments)
    try:
        print(run(parsed.root.resolve(), parsed.check))
        return 0
    except VectorError as error:
        print(f"account ID commitment vectors: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
