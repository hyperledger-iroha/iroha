#!/usr/bin/env python3
"""Generate or check `fixtures/account/rekey_vectors.json`.

Purpose
    Test vectors for Minamoto's one-time adoption import
    (`specs/account_id_commitment.md` section 9.3). They pin:

    * the re-keying function `R` of section 9.3.2, which maps a retired-layout
      account ID (`specs/account_structure.md` section 2.3: header `0x02` or
      `0x0A`, then the embedded controller) to its 50-byte commitment ID: the
      controller is validated as the retired decoder validates it, then the
      new header, the curve byte and BLAKE2b-384 over the new header followed
      by the retired ID's bytes after its header;
    * the refusals of sections 9.3.2 and 9.3.5 (non-canonical encodings,
      invalid keys, unassigned curves, malformed literals, bad checksums,
      commitment-form literals presented in a version 1 remark), each with the
      `ERR_*` code the retired decoder of the claim path reports;
    * the derived table `D`: for protocol-account domains of
      `iroha_data_model::account::protocol_domains::ALL`, the retired derived ID
      `AccountId::new(derive_non_signing_ed25519_public_key(domain, fields))`
      and the protocol ID `AccountIdBytes::protocol(domain, fields)`, and the
      wrong ID that the single-key branch of `R` would give, which is why `D`
      applies first.

    `crates/iroha_adoption_import/tests/account_rekey_vectors.rs` recomputes every
    vector with the Rust codec.

Inputs
    The 21 retired-layout IDs of `fixtures/account/address_vectors.json` and
    `fixtures/account/multisig_wire_v1.json`, written by the Rust codec, and
    the single-key and multisig controllers of
    `fixtures/account/id_commitment_vectors.json`. The commitment digest, the
    I105 codec, the input pins and the retired-layout self-check are imported
    from `scripts/account_id_commitment_vectors.py`, not copied. Everything
    else (the retired decoder, the Ed25519 point checks and the protocol-key
    derivation of `iroha_crypto::protocol_key`) uses the standard library only.

Key checks
    Every key is checked as `iroha_crypto::public_key_decode::validate` checks
    it: the structural envelope, then Ed25519 point decoding with its
    small-order and subgroup checks, secp256k1 point decompression, BLS12-381
    compressed points with their flags, canonical re-encoding and subgroup check,
    GOST R 34.10-2012 points on their curve, and SM2 points on sm2p256v1.

Modes
    (default)   write the fixture
    --check     regenerate in memory and require the committed fixture to be
                byte-identical; exit 1 on drift

TODO(account-id cutover): this retired-layout decoder exists only to pin
Minamoto's adoption import and the pre-adoption claim tooling
(`scripts/sora2_claim_recipient_table.py`). Delete this program, its fixture and
its tests together with the import after Minamoto's adoption (section 9.3.6).
"""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple, Union

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import account_id_commitment_vectors as commitment  # noqa: E402  (sibling module)

ROOT = SCRIPTS.parent
FIXTURE = Path("fixtures/account/rekey_vectors.json")
SCHEMA = "iroha.account.rekey-vectors.v1"
FORMAT_VERSION = 1
SPEC_PROVENANCE = "specs/account_id_commitment.md sections 9.3.2 and 9.3.5"

SORA = commitment.CHAIN_DISCRIMINANTS["sora"]
SENTINELS = {"sora": 0x02F1, "test": 0x0171, "dev": 0x0000}

# `remark_v1::MAX_PAYLOAD_SYMBOLS` and `LONGEST_SENTINEL_SYMBOLS` (the adoption
# import crate's `PREDECESSOR_MAX_I105_PAYLOAD_SYMBOLS` and its `n` + five digits).
MAX_PAYLOAD_SYMBOLS = 1 << 16
LONGEST_SENTINEL_SYMBOLS = 6

# Retired layout (`specs/account_structure.md` section 2.1): version 0, norm_version 1.
RETIRED_NORM_VERSION = 1
RETIRED_HEADER = {"single": 0x02, "multisig": 0x0A}
NEW_HEADER = {"single": commitment.HEADER_SINGLE, "multisig": commitment.HEADER_MULTISIG}
TAG_SINGLE, TAG_MULTISIG, TAG_SINGLE_EXTENDED = 0x00, 0x01, 0x02
MULTISIG_POLICY_VERSION = 1

ALGORITHM_BY_CURVE = {curve: name for name, curve, _, _, _ in commitment.ALGORITHMS}

# The SORA 2 burn page's recipient validator, `normalizeSoraNexusAccountId` in
# polkaswap-exchange-web `src/utils/soraNexusAccount.ts` (read at commit eb6722dc).
BURN_PAGE_SOURCE = "polkaswap-exchange-web src/utils/soraNexusAccount.ts at eb6722dc"
BURN_PAGE_CURVES = frozenset({1, 2, 4, 10, 11, 12, 13, 14, 15})

# Refusal categories (sections 9.3.2 and 9.3.5).
REFUSALS = {
    "non_canonical_encoding": "9.3.2: the controller fails the validation of section 3.2 "
                              "(a non-canonical retired encoding); 9.3.5: manual review",
    "invalid_key": "9.3.2: the controller fails the validation of section 3.2 (invalid key); "
                   "9.3.5: manual review (an invalid key)",
    "unassigned_curve": "9.3.2: the controller fails the validation of section 3.2 (no section 3.2 "
                        "curve); 9.3.5: manual review (a curve section 3.2 does not assign)",
    "invalid_multisig_policy": "9.3.2: the controller fails the validation of section 3.2 (the "
                               "multisig policy rules); 9.3.5: manual review",
    "malformed_literal": "9.3.5: manual review (a malformed literal)",
    "bad_checksum": "9.3.5: manual review (a malformed literal: the I105 checksum fails)",
    "wrong_network": "9.3.5: manual review (a malformed literal: another chain's sentinel)",
    "commitment_form_literal": "9.3.5: manual review (a version 1 remark carries a commitment-form "
                               "literal; the version 1 parser reads only the retired layout and "
                               "never falls back to the commitment parser)",
}


class VectorError(RuntimeError):
    """A drifted fixture, a changed input or a disagreement between two computations."""


class RetiredIdError(Exception):
    """A refusal of the retired decoder, with its `ERR_*` code and a short reason."""

    def __init__(self, code: str, detail: str) -> None:
        super().__init__(f"{code}: {detail}")
        self.code = code
        self.detail = detail


# ---- Ed25519 points (RFC 8032 section 5.1), as curve25519-dalek decodes them --


ED_P = 2**255 - 19
ED_L = 2**252 + 27742317777372353535851937790883648493
ED_D = -121665 * pow(121666, ED_P - 2, ED_P) % ED_P
ED_SQRT_M1 = pow(2, (ED_P - 1) // 4, ED_P)
ED_IDENTITY = (0, 1, 1, 0)

Point = Tuple[int, int, int, int]


def _ed_add(p: Point, q: Point) -> Point:
    a = (p[1] - p[0]) * (q[1] - q[0]) % ED_P
    b = (p[1] + p[0]) * (q[1] + q[0]) % ED_P
    c = 2 * p[3] * q[3] * ED_D % ED_P
    d = 2 * p[2] * q[2] % ED_P
    e, f, g, h = b - a, d - c, d + c, b + a
    return (e * f % ED_P, g * h % ED_P, f * g % ED_P, e * h % ED_P)


def _ed_mul(scalar: int, point: Point) -> Point:
    result = ED_IDENTITY
    while scalar:
        if scalar & 1:
            result = _ed_add(result, point)
        point = _ed_add(point, point)
        scalar >>= 1
    return result


def _ed_is_identity(point: Point) -> bool:
    return point[0] % ED_P == 0 and (point[1] - point[2]) % ED_P == 0


def _ed_affine(point: Point) -> Tuple[int, int]:
    inverse = pow(point[2], ED_P - 2, ED_P)
    return point[0] * inverse % ED_P, point[1] * inverse % ED_P


def ed25519_compress(point: Point) -> bytes:
    x, y = _ed_affine(point)
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def ed25519_decompress(encoded: bytes) -> Optional[Point]:
    """`CompressedEdwardsY::decompress`: the sign bit is masked from y, y is not
    required to be below p, and x = 0 with the sign bit set still decodes."""

    y = (int.from_bytes(encoded, "little") & ((1 << 255) - 1)) % ED_P
    u, v = (y * y - 1) % ED_P, (ED_D * y * y + 1) % ED_P
    x2 = u * pow(v, ED_P - 2, ED_P) % ED_P
    x = pow(x2, (ED_P + 3) // 8, ED_P)
    if (x * x - x2) % ED_P:
        x = x * ED_SQRT_M1 % ED_P
    if (x * x - x2) % ED_P:
        return None
    if x & 1:
        x = ED_P - x
    if encoded[31] >> 7:
        x = (ED_P - x) % ED_P
    return (x, y, 1, x * y % ED_P)


def ed25519_rejection(encoded: bytes) -> Optional[str]:
    """`iroha_crypto` Ed25519 key validation in its order; `None` for a valid key."""

    if len(encoded) != 32:
        return f"Ed25519 key of {len(encoded)} bytes, not 32"
    if not any(encoded):
        return "all-zero Ed25519 key"
    point = ed25519_decompress(encoded)
    if point is None:
        return "Ed25519 encoding is not a curve point"
    if ed25519_compress(point) != encoded:
        return "non-canonical Ed25519 encoding"
    if _ed_is_identity(_ed_mul(8, point)):
        return "small-order Ed25519 point"
    if not _ed_is_identity(_ed_mul(ED_L, point)):
        return "Ed25519 point outside the prime-order subgroup"
    return None


# ---- secp256k1 compressed SEC1 keys -----------------------------------------


SECP_P = 2**256 - 2**32 - 977


def secp256k1_rejection(encoded: bytes) -> Optional[str]:
    if len(encoded) != 33 or not any(encoded):
        return "secp256k1 key is not 33 non-zero bytes"
    if encoded[0] not in (0x02, 0x03):
        return "secp256k1 key is not compressed SEC1"
    x = int.from_bytes(encoded[1:], "big")
    if x >= SECP_P:
        return "secp256k1 x coordinate is not below p"
    rhs = (pow(x, 3, SECP_P) + 7) % SECP_P
    y = pow(rhs, (SECP_P + 1) // 4, SECP_P)
    if y * y % SECP_P != rhs:
        return "secp256k1 x coordinate is not on the curve"
    return None


# ---- BLS12-381 compressed keys ------------------------------------------------
#
# `iroha_crypto::signature::bls::canonical::public_key`: not all zero, then
# w3f-bls `PublicKey::from_bytes` (arkworks compressed points with the zcash
# flags: 0x80 compressed, 0x40 infinity, 0x20 the larger y; big-endian
# coordinates, a G2 x as c1 then c0; on the curve and in the prime-order
# subgroup), the canonical re-encoding equal to the input, and not the identity.
# BLS normal keys are G1 points (48 bytes), BLS small keys G2 points (96 bytes).


BLS_P = int("1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab", 16)
BLS_R = int("73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000001", 16)
Fp2 = Tuple[int, int]  # c0 + c1 u with u^2 = -1
BlsPoint = Optional[Tuple[Fp2, Fp2]]  # affine; None is the identity


def _f2_add(a: Fp2, b: Fp2) -> Fp2:
    return (a[0] + b[0]) % BLS_P, (a[1] + b[1]) % BLS_P


def _f2_sub(a: Fp2, b: Fp2) -> Fp2:
    return (a[0] - b[0]) % BLS_P, (a[1] - b[1]) % BLS_P


def _f2_mul(a: Fp2, b: Fp2) -> Fp2:
    return (a[0] * b[0] - a[1] * b[1]) % BLS_P, (a[0] * b[1] + a[1] * b[0]) % BLS_P


def _f2_inverse(a: Fp2) -> Fp2:
    inverse = pow((a[0] * a[0] + a[1] * a[1]) % BLS_P, -1, BLS_P)
    return a[0] * inverse % BLS_P, -a[1] * inverse % BLS_P


def _fp_sqrt(value: int) -> Optional[int]:
    """A square root in Fp (p = 3 mod 4), or `None`."""

    root = pow(value, (BLS_P + 1) // 4, BLS_P)
    return root if root * root % BLS_P == value % BLS_P else None


def _f2_sqrt(value: Fp2) -> Optional[Fp2]:
    """A square root in Fp2, or `None`: from a root of the norm."""

    a0, a1 = value
    if a1 == 0:
        root = _fp_sqrt(a0)
        if root is not None:
            return root, 0
        root = _fp_sqrt(-a0 % BLS_P)
        return None if root is None else (0, root)
    norm = _fp_sqrt((a0 * a0 + a1 * a1) % BLS_P)
    if norm is None:
        return None
    half = pow(2, -1, BLS_P)
    for delta in ((a0 + norm) * half % BLS_P, (a0 - norm) * half % BLS_P):
        x0 = _fp_sqrt(delta)
        if x0:
            candidate = (x0, a1 * pow(2 * x0, -1, BLS_P) % BLS_P)
            if _f2_mul(candidate, candidate) == (a0 % BLS_P, a1 % BLS_P):
                return candidate
    return None


def _bls_add(p: BlsPoint, q: BlsPoint) -> BlsPoint:
    if p is None:
        return q
    if q is None:
        return p
    (px, py), (qx, qy) = p, q
    if px == qx:
        if py != qy or py == (0, 0):
            return None
        three_x2 = _f2_mul((3, 0), _f2_mul(px, px))
        slope = _f2_mul(three_x2, _f2_inverse(_f2_add(py, py)))
    else:
        slope = _f2_mul(_f2_sub(qy, py), _f2_inverse(_f2_sub(qx, px)))
    x = _f2_sub(_f2_sub(_f2_mul(slope, slope), px), qx)
    return x, _f2_sub(_f2_mul(slope, _f2_sub(px, x)), py)


def _bls_mul(scalar: int, point: BlsPoint) -> BlsPoint:
    result: BlsPoint = None
    while scalar:
        if scalar & 1:
            result = _bls_add(result, point)
        point = _bls_add(point, point)
        scalar >>= 1
    return result


def bls_decompress(algorithm: str, encoded: bytes) -> Tuple[Optional[str], BlsPoint]:
    """Read a compressed BLS key: `(reason, None)` for a refused one, else
    `(None, point)`. The subgroup check is separate (`bls_rejection`)."""

    g2 = algorithm == "bls_small"
    if not encoded[0] & 0x80:
        return "BLS key is not a compressed point", None
    if encoded[0] & 0x40:
        return "BLS key is the point at infinity", None
    largest = bool(encoded[0] & 0x20)
    first = int.from_bytes(bytes([encoded[0] & 0x1F]) + encoded[1:48], "big")
    second = int.from_bytes(encoded[48:], "big") if g2 else 0
    if first >= BLS_P or second >= BLS_P:
        return "BLS coordinate is not below p", None
    x = (second, first) if g2 else (first, 0)
    rhs = _f2_add(_f2_mul(_f2_mul(x, x), x), (4, 4) if g2 else (4, 0))
    if g2:
        y = _f2_sqrt(rhs)
    else:
        root = _fp_sqrt(rhs[0])
        y = None if root is None else (root, 0)
    if y is None:
        return "BLS x coordinate is not on the curve", None
    negated = _f2_sub((0, 0), y)
    smaller, larger = sorted((y, negated), key=lambda value: (value[1], value[0]))
    if largest and smaller == larger:
        return "non-canonical BLS encoding", None
    return None, (x, larger if largest else smaller)


def bls_rejection(algorithm: str, encoded: bytes) -> Optional[str]:
    """`iroha_crypto` BLS key validation; `None` for a valid key."""

    reason, point = bls_decompress(algorithm, encoded)
    if reason is not None:
        return reason
    if _bls_mul(BLS_R, point) is not None:
        return "BLS point outside the prime-order subgroup"
    return None


# ---- GOST R 34.10-2012 keys ---------------------------------------------------
#
# `iroha_crypto::signature::gost::validate_public_key`: x then y, little-endian,
# not all zero, both below p, and y^2 - gy^2 = x^3 - 3x - (gx^3 - 3gx), the curve
# through the generator with a = p - 3 (`gost/parameters.rs`: p, gx, gy).


GOST_CURVES = {
    "gost3410-2012-256-paramset-a": (
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffd97", 1,
        "8d91e471e0989cda27df505a453f2b7635294f2ddf23e3b122acc99c9e9f1e14"),
    "gost3410-2012-256-paramset-b": (
        "8000000000000000000000000000000000000000000000000000000000000c99", 1,
        "3fa8124359f96680b83d1c3eb2c070e5c545c9858d03ecfb744bf8d717717efc"),
    "gost3410-2012-256-paramset-c": (
        "9b9f605f5a858107ab1ec85e6b41c8aacf846e86789051d37998f7b9022d759b", 0,
        "41ece55743711a8c3cbf3783cd08c0ee4d4dc440d4641a8f366e550dfdb3bb67"),
    "gost3410-2012-512-paramset-a": (
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffdc7", 3,
        "7503cfe87a836ae3a61b8816e25450e6ce5e1c93acf1abc1778064fdcbefa921"
        "df1626be4fd036e93d75e6a50e3a41e98028fe5fc235f5b889a589cb5215f2a4"),
    "gost3410-2012-512-paramset-b": (
        "8000000000000000000000000000000000000000000000000000000000000000"
        "000000000000000000000000000000000000000000000000000000000000006f", 2,
        "1a8f7eda389b094c2c071e3647a8940f3c123b697578c213be6dd9e6c8ec7335"
        "dcb228fd1edf4a39152cbcaaf8c0398828041055f94ceeec7e21340780fe41bd"),
}


def gost_rejection(algorithm: str, encoded: bytes) -> Optional[str]:
    p_hex, gx, gy_hex = GOST_CURVES[algorithm]
    p, gy = int(p_hex, 16), int(gy_hex, 16)
    half = len(encoded) // 2
    x, y = int.from_bytes(encoded[:half], "little"), int.from_bytes(encoded[half:], "little")
    if x >= p or y >= p:
        return f"{algorithm} coordinate is not below p"
    if (y * y - x ** 3 + 3 * x) % p != (gy * gy - gx ** 3 + 3 * gx) % p:
        return f"{algorithm} point is not on the curve"
    return None


# ---- SM2 keys -----------------------------------------------------------------
#
# `iroha_crypto::sm::verification::parse_public_payload` after the envelope: the
# uncompressed SEC1 point `04 x y` with x and y not both zero, both below p, on
# sm2p256v1 (a = p - 3; the cofactor is 1).


SM2_P = int("fffffffeffffffffffffffffffffffffffffffff00000000ffffffffffffffff", 16)
SM2_B = int("28e9fa9e9d9f5e344d5a9e4bcf6509a7f39789f515ab8f92ddbcbd414d940e93", 16)


def sm2_rejection(encoded: bytes) -> Optional[str]:
    point = encoded[2 + int.from_bytes(encoded[:2], "big"):]
    if not any(point[1:]):
        return "SM2 point with zero coordinates"
    x, y = int.from_bytes(point[1:33], "big"), int.from_bytes(point[33:], "big")
    if x >= SM2_P or y >= SM2_P:
        return "SM2 coordinate is not below p"
    if (y * y - x ** 3 + 3 * x - SM2_B) % SM2_P:
        return "SM2 point is not on the curve"
    return None


# ---- key checks -------------------------------------------------------------


def structural_rejection(algorithm: str, key: bytes) -> Optional[str]:
    """`iroha_crypto::validate_public_key_structure` for every algorithm."""

    def exact(length: int) -> Optional[str]:
        if len(key) != length or not any(key):
            return f"{algorithm} key is not {length} non-zero bytes"
        return None

    if algorithm == "sm2":
        if len(key) < 2:
            return "invalid SM2 public key envelope"
        distid = int.from_bytes(key[:2], "big")
        if distid > 0xFFFF // 8 or len(key) != 2 + distid + 65 or key[2 + distid] != 0x04:
            return "invalid SM2 public key envelope"
        try:
            key[2:2 + distid].decode("utf-8")
        except UnicodeDecodeError:
            return "invalid SM2 public key envelope"
        return None
    if algorithm == "aigis-sig2-sm3":
        coefficients = key[32:]
        if len(key) != 1312 or any(c > 236 for c in coefficients) or not any(coefficients):
            return "invalid Aigis-Sig2-SM3 public key"
        return None
    if algorithm == "secp256k1":
        return exact(33) or (None if key[0] in (2, 3) else "invalid secp256k1 public key envelope")
    lengths = {"ed25519": 32, "ml-dsa": 1952, "ml-dsa-87": 2592, "bls_normal": 48, "bls_small": 96,
               "gost3410-2012-256-paramset-a": 64, "gost3410-2012-256-paramset-b": 64,
               "gost3410-2012-256-paramset-c": 64, "gost3410-2012-512-paramset-a": 128,
               "gost3410-2012-512-paramset-b": 128}
    return exact(lengths[algorithm])


def key_rejection(algorithm: str, key: bytes) -> Optional[str]:
    """`iroha_crypto::public_key_decode::validate`; `None` for a valid key. ML-DSA
    and Aigis-Sig2-SM3 keys have no check beyond their envelope."""

    reason = structural_rejection(algorithm, key)
    if reason is not None:
        return reason
    if algorithm == "ed25519":
        return ed25519_rejection(key)
    if algorithm == "secp256k1":
        return secp256k1_rejection(key)
    if algorithm in ("bls_normal", "bls_small"):
        return bls_rejection(algorithm, key)
    if algorithm in GOST_CURVES:
        return gost_rejection(algorithm, key)
    if algorithm == "sm2":
        return sm2_rejection(key)
    return None


def check_key(algorithm: str, key: bytes) -> None:
    """Validate a key as `PublicKey::from_bytes` does.

    Raises `RetiredIdError("ERR_INVALID_PUBLIC_KEY", ...)` for a refused key.
    """

    reason = key_rejection(algorithm, key)
    if reason is not None:
        raise RetiredIdError("ERR_INVALID_PUBLIC_KEY", reason)


# ---- retired-layout decoder (the claim path's `AccountAddress` decoder) -----


@dataclass(frozen=True)
class RetiredMember:
    algorithm: str
    curve_id: int
    weight: int
    key: bytes


@dataclass(frozen=True)
class RetiredController:
    """A validated controller decoded from retired ID bytes."""

    kind: str  # "single" or "multisig"
    members: Tuple[RetiredMember, ...]  # one member of weight 0 for a single key
    threshold: int = 0
    version: int = 0

    @property
    def algorithms(self) -> List[str]:
        return [member.algorithm for member in self.members]


def _take(data: bytes, cursor: int, count: int) -> bytes:
    chunk = data[cursor:cursor + count]
    if len(chunk) != count:
        raise RetiredIdError("ERR_INVALID_LENGTH", "payload ends early")
    return chunk


def _curve(raw: int) -> str:
    algorithm = ALGORITHM_BY_CURVE.get(raw)
    if algorithm is None:
        raise RetiredIdError("ERR_UNKNOWN_CURVE", f"curve identifier {raw:#04x} is not assigned")
    return algorithm


def _check_policy(version: int, threshold: int, members: Sequence[RetiredMember]) -> None:
    """`MultisigPolicy::validate_canonical_members`, in its order (zero member
    weights are refused earlier, while the members are read)."""

    if version != MULTISIG_POLICY_VERSION:
        raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", f"policy version {version}")
    if not members:
        raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", "policy has no members")
    if threshold == 0:
        raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", "zero threshold")
    order = [(member.algorithm.encode("ascii"), member.key) for member in members]
    if any(left >= right for left, right in zip(order, order[1:])):
        raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", "members not in canonical order or repeated")
    if threshold > sum(member.weight for member in members):
        raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", "threshold above the total weight")


def decode_retired_id(data: bytes) -> RetiredController:
    """Decode and validate retired ID bytes in the order of
    `account::address::decode::canonical` and `AccountAddress::to_account_id`."""

    if not data:
        raise RetiredIdError("ERR_INVALID_LENGTH", "empty input")
    header = data[0]
    if header & 1:
        raise RetiredIdError("ERR_UNEXPECTED_EXTENSION_FLAG", f"header {header:#04x}")
    address_class = (header >> 3) & 3
    if address_class not in (0, 1):
        raise RetiredIdError("ERR_UNKNOWN_ADDRESS_CLASS", f"class {address_class}")
    if header >> 5:
        raise RetiredIdError("ERR_INVALID_HEADER_VERSION", f"version {header >> 5}")
    norm_version = (header >> 1) & 3
    if norm_version != RETIRED_NORM_VERSION:
        raise RetiredIdError("ERR_INVALID_NORM_VERSION", f"norm_version {norm_version}")
    tag = _take(data, 1, 1)[0]
    if tag in (TAG_SINGLE, TAG_SINGLE_EXTENDED):
        algorithm = _curve(_take(data, 2, 1)[0])
        if tag == TAG_SINGLE:
            length, cursor = _take(data, 3, 1)[0], 4
        else:
            length, cursor = int.from_bytes(_take(data, 3, 2), "big"), 5
            if length <= 0xFF:
                raise RetiredIdError("ERR_INVALID_LENGTH", "extended single-key form for a key of at most 255 bytes")
        key = _take(data, cursor, length)
        cursor += length
        check_key(algorithm, key)
        controller = RetiredController("single", (RetiredMember(algorithm, data[2], 0, key),))
        controller_class = 0
    elif tag == TAG_MULTISIG:
        version = _take(data, 2, 1)[0]
        threshold = int.from_bytes(_take(data, 3, 2), "big")
        count = int.from_bytes(_take(data, 5, 2), "big")
        cursor = 7
        for _ in range(count):  # preflight: every curve and length before any key
            _curve(_take(data, cursor, 1)[0])
            length = int.from_bytes(_take(data, cursor + 3, 2), "big")
            _take(data, cursor + 5, length)
            cursor += 5 + length
        cursor, members = 7, []
        for _ in range(count):
            curve_id = data[cursor]
            algorithm = ALGORITHM_BY_CURVE[curve_id]
            weight = int.from_bytes(data[cursor + 1:cursor + 3], "big")
            length = int.from_bytes(data[cursor + 3:cursor + 5], "big")
            key = data[cursor + 5:cursor + 5 + length]
            cursor += 5 + length
            check_key(algorithm, key)
            if weight == 0:
                raise RetiredIdError("ERR_INVALID_MULTISIG_POLICY", "zero member weight")
            members.append(RetiredMember(algorithm, curve_id, weight, key))
        _check_policy(version, threshold, members)
        controller = RetiredController("multisig", tuple(members), threshold, version)
        controller_class = 1
    else:
        raise RetiredIdError("ERR_UNKNOWN_CONTROLLER_TAG", f"controller tag {tag:#04x}")
    if cursor != len(data):
        raise RetiredIdError("ERR_UNEXPECTED_TRAILING_BYTES", f"{len(data) - cursor} bytes after the controller")
    if controller_class != address_class:
        raise RetiredIdError("ERR_UNSUPPORTED_ADDRESS_FORMAT", "header class differs from the controller")
    return controller


def _payload_bytes(payload: str) -> bytes:
    """I105 payload symbols to bytes whose checksum matches (`decode_i105_payload`)."""

    digits = []
    for symbol in payload:
        if symbol not in commitment.SYMBOL_INDEX:
            raise RetiredIdError("ERR_INVALID_I105_CHAR", f"symbol {symbol!r} is not in the I105 alphabet")
        digits.append(commitment.SYMBOL_INDEX[symbol])
    if len(digits) <= commitment.CHECKSUM_LEN:
        raise RetiredIdError("ERR_I105_TOO_SHORT", f"{len(digits)} symbols")
    body, checksum = digits[:-commitment.CHECKSUM_LEN], digits[-commitment.CHECKSUM_LEN:]
    zeros = len(body) - len(list(itertools.dropwhile(lambda digit: digit == 0, body)))
    number = 0
    for digit in body[zeros:]:
        number = number * 105 + digit
    data = b"\0" * zeros + (number.to_bytes((number.bit_length() + 7) // 8, "big") if number else b"")
    if commitment.i105_checksum(data) != checksum:
        raise RetiredIdError("ERR_CHECKSUM_MISMATCH", "the I105 checksum does not match")
    return data


def sentinel(discriminant: int) -> str:
    """`write_i105_sentinel`: a named chain's name, otherwise `n` and the decimal
    discriminant."""

    for name, named in SENTINELS.items():
        if named == discriminant:
            return name
    return f"n{discriminant}"


def _numeric_discriminant(rest: str, digits: int) -> Optional[int]:
    """Read just the sentinel digits. A leading zero or a named chain is not canonical."""

    text = rest[:digits]
    if len(text) != digits or any(symbol not in "0123456789" for symbol in text):
        return None
    discriminant = int(text)
    if discriminant > 0xFFFF or sentinel(discriminant) != "n" + text:
        return None
    return discriminant


def numeric_candidate(rest: str, digits: int) -> Optional[Tuple[int, str]]:
    """A canonical numeric sentinel and its payload after the caller has checked the bound."""

    discriminant = _numeric_discriminant(rest, digits)
    if discriminant is None:
        return None
    return discriminant, rest[digits:]


def numeric_sentinel_digits(rest: str) -> List[int]:
    """The canonical numeric sentinel lengths, inspecting at most five symbols after n."""

    return [digits for digits in range(1, LONGEST_SENTINEL_SYMBOLS)
            if _numeric_discriminant(rest, digits) is not None]


def exceeds_payload_bound(literal: str) -> bool:
    """Apply Rust's `remark_v1::exceeds_payload_bound` before copying any payload.

    Every canonical numeric reading must fit, including a shorter reading
    that leaves more symbols after its sentinel.
    """

    if len(literal) > MAX_PAYLOAD_SYMBOLS + LONGEST_SENTINEL_SYMBOLS:
        return True
    for name in SENTINELS:
        if literal.startswith(name):
            return len(literal) - len(name) > MAX_PAYLOAD_SYMBOLS
    if not literal.startswith("n"):
        return False
    readings = numeric_sentinel_digits(literal[1:LONGEST_SENTINEL_SYMBOLS])
    return any(len(literal) - 1 - digits > MAX_PAYLOAD_SYMBOLS for digits in readings)


def retired_literal_bytes(literal: str, expected: int = SORA) -> bytes:
    """The text step of the claim path: `AccountAddress::from_i105_for_discriminant`
    with the expected chain (`address::decode::decode_i105_literal`).

    A named sentinel's payload is decoded and its chain compared. After `n`, each
    canonical numeric sentinel of one to five digits is a reading, shortest
    first; a reading counts when its payload decodes, its bytes pass the
    retired decoder and the literal is their canonical spelling. One reading
    gives its chain (compared with `expected`), two are ambiguous, and none gives
    the first structural refusal, else the first text refusal. Check every
    reading's length before slicing a suffix or beginning base conversion.
    """

    if exceeds_payload_bound(literal):
        raise RetiredIdError("ERR_DECODE_RESOURCE_LIMIT", f"I105 payload exceeds {MAX_PAYLOAD_SYMBOLS} symbols")
    for name, discriminant in SENTINELS.items():
        if literal.startswith(name):
            data = _payload_bytes(literal[len(name):])
            if discriminant != expected:
                raise RetiredIdError("ERR_UNEXPECTED_NETWORK_PREFIX", f"sentinel {name!r}, not chain {expected}")
            return data
    if not literal.startswith("n"):
        raise RetiredIdError("ERR_MISSING_I105_SENTINEL", "no chain sentinel")
    decoded: Optional[Tuple[int, bytes]] = None
    first_error: Optional[RetiredIdError] = None
    structural_error: Optional[RetiredIdError] = None
    for digits in numeric_sentinel_digits(literal[1:LONGEST_SENTINEL_SYMBOLS]):
        end = 1 + digits
        discriminant = int(literal[1:end])
        try:
            data = _payload_bytes(literal[end:])
        except RetiredIdError as error:
            first_error = first_error or error
            continue
        try:
            decode_retired_id(data)
            if commitment.i105_encode(data, sentinel(discriminant)) != literal:
                raise RetiredIdError("ERR_UNSUPPORTED_ADDRESS_FORMAT", "not the canonical I105 spelling")
        except RetiredIdError as error:
            structural_error = structural_error or error
            continue
        if decoded is not None:
            raise RetiredIdError("ERR_UNSUPPORTED_ADDRESS_FORMAT", "the literal decodes under two sentinels")
        decoded = discriminant, data
    if decoded is None:
        raise structural_error or first_error or RetiredIdError("ERR_MISSING_I105_SENTINEL", "no chain sentinel")
    if decoded[0] != expected:
        raise RetiredIdError("ERR_UNEXPECTED_NETWORK_PREFIX", f"sentinel {sentinel(decoded[0])!r}, not chain {expected}")
    return decoded[1]


def decode_retired_literal(literal: str, expected: int = SORA) -> Tuple[bytes, RetiredController]:
    """The retired I105 branch of `parse_account_literal_with_world`: decode, validate
    the controller, then require the canonical spelling."""

    data = retired_literal_bytes(literal, expected)
    controller = decode_retired_id(data)
    if commitment.i105_encode(data, sentinel(expected)) != literal:
        raise RetiredIdError("ERR_UNSUPPORTED_ADDRESS_FORMAT", "not the canonical I105 spelling")
    return data, controller


def refusal_category(error: RetiredIdError) -> str:
    """Map a retired decoder refusal to its section 9.3.2 or 9.3.5 category."""

    if error.code == "ERR_INVALID_NORM_VERSION" and error.detail == "norm_version 2":
        return "commitment_form_literal"
    if error.code == "ERR_UNKNOWN_ADDRESS_CLASS" and error.detail == "class 2":
        return "commitment_form_literal"
    return {
        "ERR_INVALID_PUBLIC_KEY": "invalid_key",
        "ERR_UNKNOWN_CURVE": "unassigned_curve",
        "ERR_INVALID_MULTISIG_POLICY": "invalid_multisig_policy",
        "ERR_CHECKSUM_MISMATCH": "bad_checksum",
        "ERR_UNEXPECTED_NETWORK_PREFIX": "wrong_network",
        "ERR_INVALID_I105_CHAR": "malformed_literal",
        "ERR_I105_TOO_SHORT": "malformed_literal",
        "ERR_MISSING_I105_SENTINEL": "malformed_literal",
        "ERR_DECODE_RESOURCE_LIMIT": "resource_limit",
    }.get(error.code, "non_canonical_encoding")


# ---- R ----------------------------------------------------------------------


@dataclass(frozen=True)
class Rekeyed:
    retired: bytes
    controller: RetiredController
    preimage: bytes
    new_id: bytes


def rekey(retired: bytes) -> Rekeyed:
    """`R` for a single-key or multisig ID (section 9.3.2, second bullet).

    Raises `RetiredIdError` when the controller fails validation. The caller
    applies the derived table `D` first.
    """

    controller = decode_retired_id(retired)
    header = NEW_HEADER[controller.kind]
    preimage = bytes([header]) + retired[1:]
    curve = controller.members[0].curve_id if controller.kind == "single" else 0x00
    new_id = bytes([header, curve]) + commitment.commitment_digest(preimage)
    # The same ID from the decoded controller with the commitment generator's encoder.
    if controller.kind == "single":
        _, recomputed = commitment.single_id(curve, controller.members[0].key)
    else:
        members = [(m.algorithm, m.weight, m.key) for m in controller.members]
        _, recomputed = commitment.multisig_id(controller.threshold, members)
    if recomputed != new_id:
        raise VectorError(f"R differs from the section 3.2 commitment for {retired[:8].hex()}")
    return Rekeyed(retired, controller, preimage, new_id)


# ---- protocol accounts (`iroha_crypto::protocol_key`) -----------------------


NON_SIGNING_TRANSCRIPT = b"iroha:non-signing-ed25519-public-point:v1"
# `protocol_key.rs` unit test: (iroha:test:protocol-account:v1, [alpha, beta]).
PROTOCOL_KEY_CHECK = (b"iroha:test:protocol-account:v1", (b"alpha", b"beta"),
                      "d6b6ade89559b7d0843988f5e07512785d2d3637ba7af99eba93f8c36c7a36a1")


def derive_non_signing_ed25519_key(domain: bytes, fields: Sequence[bytes]) -> Tuple[bytes, int]:
    """`derive_non_signing_ed25519_public_key`: the first SHA-512 candidate that is a
    canonical Ed25519 point of the prime-order subgroup, not small order. Returns
    the key and its counter."""

    def framed(value: bytes) -> bytes:
        return commitment.u64(len(value)) + value

    prefix = framed(NON_SIGNING_TRANSCRIPT) + framed(domain) + commitment.u64(len(fields))
    prefix += b"".join(framed(field) for field in fields)
    for counter in itertools.count():
        candidate = hashlib.sha512(prefix + commitment.u64(counter)).digest()[:32]
        if ed25519_rejection(candidate) is None:
            return candidate, counter
    raise AssertionError("unreachable")


def retired_single_id(curve_id: int, key: bytes) -> bytes:
    return bytes([RETIRED_HEADER["single"]]) + commitment.single_payload(curve_id, key)


def retired_multisig_id(threshold: int, members: Sequence[Tuple[str, int, bytes]]) -> bytes:
    return bytes([RETIRED_HEADER["multisig"]]) + commitment.multisig_payload(
        threshold, commitment.canonical_members(members))


# ---- the burn page's validator ----------------------------------------------


JS_WHITESPACE = frozenset(
    "\u0009\u000a\u000b\u000c\u000d          "
    "        　﻿"
)


def js_trim(value: str) -> str:
    start, end = 0, len(value)
    while start < end and value[start] in JS_WHITESPACE:
        start += 1
    while end > start and value[end - 1] in JS_WHITESPACE:
        end -= 1
    return value[start:end]


def burn_page_accepts(value: str) -> bool:
    """`normalizeSoraNexusAccountId` of the burn page, rule for rule.

    It reads the header's extension bit and class only (not its version or
    normalization version), requires curves in `BURN_PAGE_CURVES`, non-zero key
    lengths and exact payload lengths, and checks no key, no multisig policy
    rule and not the multisig version byte.
    """

    trimmed = js_trim(value)
    if not trimmed.startswith("sora"):
        return False
    digits = [commitment.SYMBOL_INDEX.get(symbol) for symbol in trimmed[4:]]
    if None in digits or len(digits) <= commitment.CHECKSUM_LEN:
        return False
    body, checksum = digits[:-commitment.CHECKSUM_LEN], digits[-commitment.CHECKSUM_LEN:]
    little = [0]  # `decodeBaseNDigits`: little-endian bytes starting from [0]
    for digit in body:
        carry = digit
        for index, byte in enumerate(little):
            value_ = byte * 105 + carry
            little[index], carry = value_ & 0xFF, value_ >> 8
        while carry:
            little.append(carry & 0xFF)
            carry >>= 8
    zeros = len(body) - len(list(itertools.dropwhile(lambda digit: digit == 0, body)))
    data = bytes(zeros) + bytes(reversed(little))
    if commitment.i105_checksum(data) != checksum or len(data) < 2:
        return False

    def u16_at(offset: int) -> Optional[int]:
        return None if offset + 1 >= len(data) else int.from_bytes(data[offset:offset + 2], "big")

    header = data[0]
    if header & 1 or (header >> 3) & 3 not in (0, 1):
        return False
    if (header >> 3) & 3 == 0:
        tag = data[1]
        if len(data) < 3 or data[2] not in BURN_PAGE_CURVES:
            return False
        if tag == TAG_SINGLE:
            return len(data) > 3 and data[3] != 0 and 4 + data[3] == len(data)
        if tag == TAG_SINGLE_EXTENDED:
            length = u16_at(3)
            return length is not None and length > 0xFF and 5 + length == len(data)
        return False
    if data[1] != TAG_MULTISIG or u16_at(3) is None or u16_at(5) is None:
        return False
    cursor = 7
    for _ in range(u16_at(5) or 0):
        if cursor >= len(data) or data[cursor] not in BURN_PAGE_CURVES:
            return False
        if u16_at(cursor + 1) is None:
            return False
        length = u16_at(cursor + 3)
        if not length:
            return False
        cursor += 5 + length
        if cursor > len(data):
            return False
    return cursor == len(data)


# ---- vectors ----------------------------------------------------------------


def _literals(identifier: bytes) -> Dict[str, str]:
    return {sentinel: commitment.i105_encode(identifier, sentinel) for sentinel in ("sora", "test")}


def _controller_summary(controller: RetiredController) -> Dict[str, Any]:
    if controller.kind == "single":
        member = controller.members[0]
        return {"kind": "single", "algorithm": member.algorithm, "curve_id": member.curve_id,
                "key_len": len(member.key)}
    return {"kind": "multisig", "version": controller.version, "threshold": controller.threshold,
            "member_count": len(controller.members),
            "member_algorithms": sorted(set(controller.algorithms))}


def _positive(case_id: str, source: str, retired: bytes, fixture_literal: Optional[str]) -> Dict[str, Any]:
    result = rekey(retired)
    literal = commitment.i105_encode(retired, "sora")
    if fixture_literal is not None and literal != fixture_literal:
        raise VectorError(f"{case_id}: retired literal differs from {source}")
    if decode_retired_literal(literal)[0] != retired:
        raise VectorError(f"{case_id}: retired literal does not decode")
    case: Dict[str, Any] = {
        "case_id": case_id,
        "source": source,
        "class": result.controller.kind,
        "controller": _controller_summary(result.controller),
        "burn_page_accepts": burn_page_accepts(literal),
        "retired_id_hex": retired.hex(),
        "retired_i105": {"sora": literal},
        "preimage_len": len(result.preimage),
        "preimage_blake2b256_hex": hashlib.blake2b(result.preimage, digest_size=32).hexdigest(),
        "new_id_hex": result.new_id.hex(),
        "new_i105": _literals(result.new_id),
    }
    if len(result.preimage) <= 128:
        case["preimage_hex"] = result.preimage.hex()
    return case


def positive_vectors(root: Path) -> List[Dict[str, Any]]:
    account = root / "fixtures/account"
    cases: List[Dict[str, Any]] = []
    addresses = json.loads((account / "address_vectors.json").read_text(encoding="utf-8"))
    for index, case in enumerate(addresses["cases"]["positive"], 1):
        cases.append(_positive(f"R{index}", f"address_vectors.json {case['case_id']}",
                               bytes.fromhex(case["encodings"]["canonical_hex"][2:]),
                               case["encodings"]["i105"]["string"]))
    wire = json.loads((account / "multisig_wire_v1.json").read_text(encoding="utf-8"))
    for case in wire["positive"]:
        cases.append(_positive(f"R{len(cases) + 1}", f"multisig_wire_v1.json {case['name']}",
                               bytes.fromhex(case["canonical_address_hex"]), case["i105"]))
    # The commitment vectors' controllers in the retired layout: R must give their IDs.
    vectors = json.loads((account / "id_commitment_vectors.json").read_text(encoding="utf-8"))
    for vector in vectors["positive"]:
        controller = vector.get("controller")
        if controller is None:
            continue
        if controller["kind"] == "single":
            retired = retired_single_id(controller["curve_id"], bytes.fromhex(controller["public_key_hex"]))
        else:
            members = [(m["algorithm"], m["weight"], bytes.fromhex(m["public_key_hex"]))
                       for m in controller["members"]]
            retired = retired_multisig_id(controller["threshold"], members)
        case = _positive(f"R{len(cases) + 1}", f"id_commitment_vectors.json {vector['case_id']} "
                         "controller in the retired layout", retired, None)
        if case["new_id_hex"] != vector["id_hex"]:
            raise VectorError(f"R of {vector['case_id']}'s retired form is not {vector['case_id']}")
        case["commitment_vector"] = vector["case_id"]
        cases.append(case)
    seen: Dict[str, str] = {}
    for case in cases:
        for key in ("retired_id_hex", "new_id_hex"):
            if case[key] in seen and seen[case[key]] != case["case_id"]:
                raise VectorError(f"{case['case_id']} repeats {seen[case[key]]}'s {key}: R must be injective")
            seen[case[key]] = case["case_id"]
    return cases


def _refusal(case_id: str, layer: str, value: Union[bytes, str], note: str) -> Dict[str, Any]:
    literal = commitment.i105_encode(value, "sora") if isinstance(value, bytes) else value
    try:
        if isinstance(value, bytes):
            decode_retired_id(value)
        decode_retired_literal(literal)
    except RetiredIdError as error:
        category = refusal_category(error)
        case = {"case_id": case_id, "layer": layer, "retired_decoder_error": error.code,
                "detail": error.detail, "refusal": category, "spec_reason": REFUSALS[category],
                "i105": literal, "burn_page_accepts": burn_page_accepts(literal), "note": note}
        if isinstance(value, bytes):
            case["input_hex"] = value.hex()
        return case
    raise VectorError(f"{case_id}: the retired decoder accepts it")


def _secp256k1_off_curve(start: bytes) -> bytes:
    x = int.from_bytes(start[1:], "big")
    while True:
        x += 1
        candidate = bytes([0x02]) + x.to_bytes(32, "big")
        if secp256k1_rejection(candidate) == "secp256k1 x coordinate is not on the curve":
            return candidate


def negative_vectors(root: Path) -> List[Dict[str, Any]]:
    account = root / "fixtures/account"
    addresses = json.loads((account / "address_vectors.json").read_text(encoding="utf-8"))["cases"]["positive"]
    single = bytes.fromhex(addresses[0]["encodings"]["canonical_hex"][2:])  # 02 00 01 20 key
    key = single[4:]
    two_of_two = bytes.fromhex(addresses[3]["encodings"]["canonical_hex"][2:])  # wonderland 2-of-2
    vectors = {v["case_id"]: v for v in json.loads(
        (account / "id_commitment_vectors.json").read_text(encoding="utf-8"))["positive"]}
    test1_point = ed25519_decompress(bytes.fromhex(commitment.RFC8032_TEST1))
    assert test1_point is not None
    order_two = (0, ED_P - 1, 1, 0)
    mixed = ed25519_compress(_ed_add(test1_point, order_two))
    member_a, member_b = two_of_two[7:7 + 37], two_of_two[7 + 37:]
    secp_key = bytes.fromhex((account / "secp256k1_public_key.hex").read_text(encoding="utf-8").strip())
    literal = addresses[0]["encodings"]["i105"]["string"]
    out = [
        _refusal("RN1", "id_bytes", bytes([0x02, TAG_SINGLE_EXTENDED, 0x01, 0x00, 0x20]) + key,
                 "extended single-key form (tag 0x02) for a 32-byte key; canonical only above 255 bytes"),
        _refusal("RN2", "id_bytes", bytes([0x00]) + single[1:],
                 "header 0x00 (norm_version 0) before a valid single-key payload; the burn page "
                 "reads only the extension bit and the class of the header"),
        _refusal("RN3", "id_bytes", bytes([0x22]) + single[1:],
                 "header 0x22 (header version 1) before a valid single-key payload"),
        _refusal("RN4", "id_bytes", two_of_two[:7] + member_b + member_a,
                 "the 2-of-2 multisig of address_vectors.json with its members swapped: not in "
                 "canonical order; the burn page checks no policy rule"),
        _refusal("RN5", "id_bytes", single + b"\x00", "a zero byte after a valid single-key payload"),
        _refusal("RN6", "id_bytes", bytes([0x02, 0x00, 0x01, 0x20, 0x01]) + bytes(31),
                 "Ed25519 identity point: small order"),
        _refusal("RN7", "id_bytes", bytes([0x02, 0x00, 0x01, 0x20]) + mixed,
                 "RFC 8032 TEST 1 point plus the point of order 2: outside the prime-order subgroup"),
        _refusal("RN8", "id_bytes", bytes([0x02, 0x00, 0x01, 0x20]) + (ED_P + 1).to_bytes(32, "little"),
                 "y = p + 1: a non-canonical encoding of the identity"),
        _refusal("RN9", "id_bytes", bytes([0x02, 0x00, 0x04, 0x21]) + _secp256k1_off_curve(secp_key),
                 "secp256k1 x coordinate with no curve point"),
        _refusal("RN10", "id_bytes", bytes([0x02, 0x00, 0x06, 0x20]) + key,
                 "curve 0x06, assigned to no algorithm. No curve exists that the retired layout "
                 "accepted and section 3.2 does not assign: the retired decoder's registry is "
                 "section 3.2's thirteen identifiers, and the burn page accepts a subset of them"),
        _refusal("RN11", "id_bytes", two_of_two[:3] + b"\x00\x00" + two_of_two[5:],
                 "multisig threshold 0"),
        _refusal("RN12", "id_bytes", bytes([0x0A, TAG_MULTISIG, 0x01, 0x00, 0x01, 0x00, 0x00]),
                 "multisig with no members; the burn page accepts it"),
        _refusal("RN13", "id_bytes", two_of_two[:2] + b"\x02" + two_of_two[3:],
                 "multisig policy version 2; the burn page skips the version byte"),
        _refusal("RN14", "id_bytes", bytes([0x02, 0x00, 0x01, 0x1F]) + key[:31],
                 "31-byte Ed25519 key; the burn page accepts any non-zero key length"),
        _refusal("RL1", "i105", literal[:-1] + "0", "the last symbol replaced by `0`, outside the alphabet"),
        _refusal("RL2", "i105", "sora" + literal[4:10], "six payload symbols: no room for a payload"),
        _refusal("RL3", "i105", literal[:-1] + ("2" if literal[-1] != "2" else "3"),
                 "the last checksum symbol changed"),
        _refusal("RL4", "i105", literal[4:], "the sentinel removed"),
        _refusal("RL5", "i105", commitment.i105_encode(single, "test"),
                 "a valid retired literal under the `test` sentinel"),
        _refusal("RL6", "i105", vectors["V1"]["i105"]["sora"],
                 "commitment-form single-key literal (section 10 V1) in a version 1 remark"),
        _refusal("RL7", "i105", vectors["V5"]["i105"]["sora"],
                 "commitment-form multisig literal (section 10 V5) in a version 1 remark"),
        _refusal("RL8", "i105", vectors["V7"]["i105"]["sora"],
                 "commitment-form protocol literal (section 10 V7) in a version 1 remark"),
        _refusal("RL9", "i105", vectors["V3"]["i105"]["sora"],
                 "commitment-form ML-DSA-65 literal (section 10 V3) in a version 1 remark: its "
                 "curve byte 0x02 is the retired extended single-key tag, so the burn page "
                 "refuses it on the key length, not on the controller tag"),
    ]
    return out


# Derived protocol accounts: domains of `protocol_domains::ALL` with fields of their
# owners' shape. The values are examples; the derivations are what is pinned.
DERIVED_INPUTS = (
    ("D1", "iroha-native-asset-escrow-v1", "iroha_core smartcontracts/isi/escrow.rs",
     "network ID (32 bytes), escrow ID hash (32 bytes), asset definition literal",
     [bytes(range(32)), bytes(range(32, 64)), b"62Fk4FPcMuLvW5QjDGNF2a4jAmjM"]),
    ("D2", "iroha:bond:vault:v1", "iroha_data_model bond.rs",
     "asset definition AID bytes",
     [bytes.fromhex("00112233445566778899aabbccddeeff")]),
    ("D3", "iroha:sccp:v1:route-escrow", "iroha_data_model sccp/escrow.rs",
     "network ID (32 bytes), route ID, asset label",
     [bytes(range(64, 96)), b"taira_eth_xor", b"xor"]),
    ("D4", "iroha:localnet:gas-custody:v1", "iroha_deploy localnet/genesis.rs and sora_network.rs",
     "genesis public key in its text form",
     [("ed0120" + commitment.RFC8032_TEST1.upper()).encode("ascii")]),
)


def derived_vectors() -> List[Dict[str, Any]]:
    domain, fields, expected = PROTOCOL_KEY_CHECK
    if derive_non_signing_ed25519_key(domain, fields)[0].hex() != expected:
        raise VectorError("protocol-key derivation differs from the protocol_key.rs unit test")
    out = []
    for case_id, domain_text, owner, shape, fields in DERIVED_INPUTS:
        domain = domain_text.encode("ascii")
        key, counter = derive_non_signing_ed25519_key(domain, fields)
        retired = retired_single_id(commitment.CURVE["ed25519"], key)
        _, protocol = commitment.protocol_id(domain, fields)
        wrong = rekey(retired).new_id
        if wrong == protocol:
            raise VectorError(f"{case_id}: the single-key branch gives the protocol ID")
        out.append({
            "case_id": case_id,
            "domain_ascii": domain_text,
            "owner": owner,
            "fields_shape": shape,
            "fields_hex": [field.hex() for field in fields],
            "derived_ed25519_key_hex": key.hex(),
            "derivation_counter": counter,
            "retired_id_hex": retired.hex(),
            "retired_i105": {"sora": commitment.i105_encode(retired, "sora")},
            "new_id_hex": protocol.hex(),
            "new_i105": _literals(protocol),
            "single_key_branch_id_hex": wrong.hex(),
            "single_key_branch_note": "R's single-key branch applied to the retired derived ID: a "
                                      "single-key ID of the derived point, which no key controls and "
                                      "which differs from the protocol ID; D applies first",
        })
    return out


def build_fixture(root: Path) -> Tuple[Dict[str, Any], int]:
    reproduced = commitment.retired_layout_self_check(root, commitment.load_inputs(root))
    assigned = {curve for _, curve, _, _, _ in commitment.ALGORITHMS}
    if not BURN_PAGE_CURVES <= assigned:
        raise VectorError("the burn page accepts a curve that section 3.2 does not assign")
    fixture = {
        "schema": SCHEMA,
        "format_version": FORMAT_VERSION,
        "specification": SPEC_PROVENANCE,
        "generator": "scripts/account_rekey_vectors.py",
        "conventions": {
            "hex": "lowercase, no prefix",
            "rekey": "new_id = new header | curve byte (0x00 for multisig) | BLAKE2b-384(new header | "
                     "retired ID bytes after the header), after the retired decoder validates the "
                     "controller; new header 0x04 for single key, 0x0C for multisig",
            "retired_decoder": "AccountAddress::from_i105_for_discriminant(literal, Some(753)), the "
                               "canonical-spelling check and AccountAddress::to_account_id, as the "
                               "claim path parses sora_nexus_claim_recipient today",
            "burn_page": BURN_PAGE_SOURCE,
            "derived": "retired_id = AccountId::new(derive_non_signing_ed25519_public_key(domain, "
                       "fields)); new_id = AccountIdBytes::protocol(domain, fields)",
        },
        "refusals": REFUSALS,
        "burn_page_curves": sorted(BURN_PAGE_CURVES),
        "positive": positive_vectors(root),
        "negative": negative_vectors(root),
        "derived": derived_vectors(),
    }
    return fixture, reproduced


def run(root: Path, check: bool) -> str:
    fixture, reproduced = build_fixture(root)
    text = commitment.render(fixture)
    target = root / FIXTURE
    summary = (f"{len(fixture['positive'])} positive, {len(fixture['negative'])} negative and "
               f"{len(fixture['derived'])} derived vectors, {reproduced} retired-layout encodings reproduced")
    if check:
        if not target.is_file() or target.read_text(encoding="utf-8") != text:
            raise VectorError(f"{FIXTURE} is stale; rerun without --check")
        return f"{FIXTURE} matches: {summary}"
    target.write_text(text, encoding="utf-8")
    return f"wrote {FIXTURE}: {summary}"


def main(arguments: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare instead of writing")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root (default: this checkout)")
    parsed = parser.parse_args(arguments)
    try:
        print(run(parsed.root.resolve(), parsed.check))
        return 0
    except (VectorError, commitment.VectorError) as error:
        print(f"account rekey vectors: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
