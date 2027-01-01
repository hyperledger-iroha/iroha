"""Hashing a commit message to G2 inside a Solana program (`specs/sccp.md` §3.8 step 8, §5.6).

Solana's BLS12-381 syscalls (SIMD-0388) add and decompress points and compute the
pairing, but none maps a field element to the curve. The program maps the two
field elements itself. Square roots and inverses are too expensive there, so the
caller supplies them as *hints* and the program checks each with one or two
multiplications. A wrong hint is refused (`BadHint`); it can never change the
point, because every checked relation has at most the two solutions `±y`, and
`sgn0` selects one of them.

The hints for one message are four field elements, 96 bytes each in the
`c1 ‖ c0` order of the point encodings. With `d_i = Z²u_i⁴ + Zu_i²`, or one where
that sum is zero, and `e_i = x_den · y_den` of the 3-isogeny at the mapped point:

1. `1 / (d_0 · d_1)`;
2. for `u_0`, a square root of `g(x1)` if it is a square, else of `g(x2)`;
3. the same for `u_1`;
4. `1 / (e_0 · e_1)`.

This module is the independent reference: `hints` prepares them, `hash_with_hints`
is the program's check, and `constants_rs` writes the program's `constants.rs`.
"""

from __future__ import annotations

from .bls12_381 import (
    BLS_X,
    F2_ONE,
    G1_GENERATOR,
    P,
    f2_add,
    f2_inv,
    f2_is_square,
    f2_is_zero,
    f2_mul,
    f2_neg,
    f2_sgn0,
    f2_sqr,
    f2_sqrt,
    g1_neg,
    g2_add,
    g2_neg,
)
from .common import SccpError, be
from .hash_to_curve import (
    _ISO_X_DEN,
    _ISO_X_NUM,
    _ISO_Y_DEN,
    _ISO_Y_NUM,
    DST_SIG,
    ISO_A,
    ISO_B,
    SSWU_Z,
    _poly,
    hash_to_field_fp2,
)

HINT_LEN = 384
"""Four field elements of 96 bytes."""

XI = (1, 1)
MINUS_B_OVER_A = f2_mul(f2_neg(ISO_B), f2_inv(ISO_A))
B_OVER_ZA = f2_mul(ISO_B, f2_inv(f2_mul(SSWU_Z, ISO_A)))


def _f2_pow(base, exponent: int):
    out = F2_ONE
    for bit in bin(exponent)[2:]:
        out = f2_sqr(out)
        if bit == "1":
            out = f2_mul(out, base)
    return out


PSI_X = f2_inv(_f2_pow(XI, (P - 1) // 3))
PSI_Y = f2_inv(_f2_pow(XI, (P - 1) // 2))


def _conj(a):
    return (a[0], -a[1] % P)


PSI2_X = f2_mul(PSI_X, _conj(PSI_X))
PSI2_Y = f2_mul(PSI_Y, _conj(PSI_Y))
assert PSI2_X[1] == 0 and PSI2_Y == (P - 1, 0), "ψ² scales x by a base-field constant and negates y"


def encode_fp2(value) -> bytes:
    """`c1 ‖ c0`, big-endian."""
    return be(value[1], 48) + be(value[0], 48)


def decode_fp2(data: bytes):
    c1, c0 = int.from_bytes(data[:48], "big"), int.from_bytes(data[48:96], "big")
    if len(data) != 96 or c0 >= P or c1 >= P:
        raise SccpError("BadHint", "not a field element")
    return (c0, c1)


def _curve(x):
    """`g(x) = x³ + A'x + B'` of the isogenous curve."""
    return f2_add(f2_mul(f2_add(f2_sqr(x), ISO_A), x), ISO_B)


def _denominator(u):
    """`(Zu², d, whether the sum was zero)`."""
    zu2 = f2_mul(SSWU_Z, f2_sqr(u))
    total = f2_add(f2_sqr(zu2), zu2)
    return (zu2, F2_ONE, True) if f2_is_zero(total) else (zu2, total, False)


def _x1(inverse, zero: bool):
    return B_OVER_ZA if zero else f2_mul(MINUS_B_OVER_A, f2_add(F2_ONE, inverse))


def _isogeny_denominator(x):
    return f2_mul(_poly(_ISO_X_DEN, x), _poly(_ISO_Y_DEN, x))


def hints(message: bytes) -> bytes:
    """The hints for one 32-byte commit message."""
    parts = [_denominator(u) for u in hash_to_field_fp2(message, DST_SIG)]
    roots, denominators = [], []
    for zu2, denominator, zero in parts:
        x = _x1(f2_inv(denominator), zero)
        if not f2_is_square(_curve(x)):
            x = f2_mul(zu2, x)
        root = f2_sqrt(_curve(x))
        assert root is not None
        roots.append(root)
        denominators.append(_isogeny_denominator(x))
    values = [f2_inv(f2_mul(parts[0][1], parts[1][1])), *roots, f2_inv(f2_mul(*denominators))]
    return b"".join(encode_fp2(value) for value in values)


def _inverses(values, product_inverse):
    """The inverses of two field elements from the claimed inverse of their product."""
    if f2_mul(f2_mul(values[0], values[1]), product_inverse) != F2_ONE:
        raise SccpError("BadHint", "inverse")
    return f2_mul(product_inverse, values[1]), f2_mul(product_inverse, values[0])


def _on_isogenous_curve(u, zu2, x, root):
    """The mapped point of `u`, given `x1` and a claimed square root."""
    square = f2_sqr(root)
    if square != _curve(x):
        # Exactly one of g(x1) and g(x2) is a square unless both are zero, so this branch is not a choice.
        x = f2_mul(zu2, x)
        if square != _curve(x):
            raise SccpError("BadHint", "square root")
    return x, root if f2_sgn0(u) == f2_sgn0(root) else f2_neg(root)


def _isogeny(x, y, inverse):
    return (
        f2_mul(f2_mul(_poly(_ISO_X_NUM, x), _poly(_ISO_Y_DEN, x)), inverse),
        f2_mul(f2_mul(f2_mul(y, _poly(_ISO_Y_NUM, x)), _poly(_ISO_X_DEN, x)), inverse),
    )


def _psi(pt):
    return (f2_mul(_conj(pt[0]), PSI_X), f2_mul(_conj(pt[1]), PSI_Y))


def _psi2(pt):
    return (f2_mul(pt[0], PSI2_X), f2_neg(pt[1]))


def _times_x(pt):
    """`[x]P` for the (negative) curve parameter, with additions only: 63 doublings and 5 additions."""
    acc = pt
    for bit in bin(abs(BLS_X))[3:]:
        acc = g2_add(acc, acc)
        if bit == "1":
            acc = g2_add(acc, pt)
    return g2_neg(acc)


def clear_cofactor(pt):
    """RFC 9380 Appendix G.3, whose result equals multiplication by `h_eff`.

    Solana's scalar multiplication refuses points outside the subgroup, so the
    program uses its unchecked additions.
    """
    t1 = _times_x(pt)
    t2 = _psi(pt)
    t3 = g2_add(_psi2(g2_add(pt, pt)), g2_neg(t2))
    t2 = _times_x(g2_add(t1, t2))
    return g2_add(g2_add(g2_add(t3, t2), g2_neg(t1)), g2_neg(pt))


def hash_with_hints(message: bytes, data: bytes):
    """The program's `hash_to_G2`; raises `BadHint` for any wrong hint."""
    if len(data) != HINT_LEN:
        raise SccpError("BadHint", "length")
    us = hash_to_field_fp2(message, DST_SIG)
    inverse, root0, root1, isogeny = (decode_fp2(data[96 * i : 96 * i + 96]) for i in range(4))
    parts = [_denominator(u) for u in us]
    inverses = _inverses([part[1] for part in parts], inverse)
    points = [
        _on_isogenous_curve(u, zu2, _x1(inverse, zero), root)
        for u, (zu2, _, zero), inverse, root in zip(us, parts, inverses, (root0, root1))
    ]
    inverses = _inverses([_isogeny_denominator(x) for x, _ in points], isogeny)
    q0, q1 = (_isogeny(x, y, inverse) for (x, y), inverse in zip(points, inverses))
    return clear_cofactor(g2_add(q0, q1))


# --- constants.rs ------------------------------------------------------------

# Montgomery radix of the program: 14 digits of 28 bits.
_R = 1 << 392


def _limbs(value: int) -> str:
    words = [(value >> (64 * i)) & ((1 << 64) - 1) for i in range(6)]
    return "[" + ", ".join(f"0x{w:016x}" for w in words) + "]"


def _fp(value: int) -> str:
    return f"Fp({_limbs(value * _R % P)})"


def _fp2(value) -> str:
    return f"Fp2 {{ c0: {_fp(value[0] % P)}, c1: {_fp(value[1] % P)} }}"


def _base58(text: str) -> bytes:
    alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
    value = 0
    for char in text:
        value = value * 58 + alphabet.index(char)
    return value.to_bytes(32, "big")


SOLANA_MAINNET_GENESIS = _base58("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d")
# None of the three token programs has an upgrade authority on mainnet, unlike Token-2022.
TOKEN_PROGRAM = _base58("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
METADATA_PROGRAM = _base58("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s")
UPGRADEABLE_LOADER = _base58("BPFLoaderUpgradeab1e11111111111111111111111")
ASSOCIATED_TOKEN_PROGRAM = _base58("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL")


def constants_rs() -> str:
    """The program's `src/constants.rs` (before rustfmt)."""
    minus_g1 = g1_neg(G1_GENERATOR)

    def table(name: str, doc: str, coeffs) -> str:
        rows = "".join(f"    {_fp2(c)},\n" for c in coeffs)
        return f"/// {doc}, from degree 0 up.\npub const {name}: [Fp2; {len(coeffs)}] = [\n{rows}];\n"

    def array(name: str, doc: str, data: bytes) -> str:
        body = ", ".join(f"0x{b:02x}" for b in data)
        return f"/// {doc}\npub const {name}: [u8; {len(data)}] = [{body}];\n"

    return "".join(
        [
            "//! Numeric constants, generated from the Python reference. Do not edit.\n//!\n"
            "//! `python3 scripts/sccp_reference/solana.py --write` writes this file and `--check` compares it.\n\n"
            "use crate::field::{Fp, Fp2};\n\n",
            f"/// The base field modulus, least significant word first.\npub const P: [u64; 6] = {_limbs(P)};\n",
            "/// `P` in digits of 28 bits, least significant first.\npub const P_DIGITS: [u64; 14] = "
            f"[{', '.join(f'0x{P >> 28 * i & (1 << 28) - 1:07x}' for i in range(14))}];\n",
            f"/// `−P⁻¹ mod 2^28`.\npub const MONT_INV: u64 = 0x{-pow(P, -1, 1 << 28) % (1 << 28):07x};\n",
            f"/// `R = 2^392 mod P`.\npub const MONT_R: [u64; 6] = {_limbs(_R % P)};\n",
            f"/// `R² mod P`.\npub const MONT_R2: [u64; 6] = {_limbs(_R * _R % P)};\n",
            f"/// `2^384 · R² mod P`.\npub const MONT_R2_HIGH: [u64; 6] = {_limbs((_R * _R << 384) % P)};\n",
            f"/// `A'` of the isogenous curve.\npub const ISO_A: Fp2 = {_fp2(ISO_A)};\n",
            f"/// `B'` of the isogenous curve.\npub const ISO_B: Fp2 = {_fp2(ISO_B)};\n",
            f"/// `Z` of the simplified SWU map.\npub const SSWU_Z: Fp2 = {_fp2(SSWU_Z)};\n",
            f"/// `−B'/A'`.\npub const MINUS_B_OVER_A: Fp2 = {_fp2(MINUS_B_OVER_A)};\n",
            f"/// `B'/(Z·A')`.\npub const B_OVER_ZA: Fp2 = {_fp2(B_OVER_ZA)};\n",
            table("ISO_X_NUM", "Numerator of the isogeny's `x`", _ISO_X_NUM),
            table("ISO_X_DEN", "Denominator of the isogeny's `x`", _ISO_X_DEN),
            table("ISO_Y_NUM", "Numerator of the isogeny's `y`", _ISO_Y_NUM),
            table("ISO_Y_DEN", "Denominator of the isogeny's `y`", _ISO_Y_DEN),
            f"/// Factor of `x` in the endomorphism `ψ`.\npub const PSI_X: Fp2 = {_fp2(PSI_X)};\n",
            f"/// Factor of `y` in the endomorphism `ψ`.\npub const PSI_Y: Fp2 = {_fp2(PSI_Y)};\n",
            f"/// Factor of `x` in `ψ²`, an element of the base field; `ψ²` negates `y`.\npub const PSI2_X: Fp = {_fp(PSI2_X[0])};\n",
            f"/// Absolute value of the (negative) curve parameter.\npub const CURVE_X: u64 = 0x{abs(BLS_X):016x};\n",
            array("MINUS_G1", "The negated generator of G1, uncompressed.", be(minus_g1[0], 48) + be(minus_g1[1], 48)),
            array("SOLANA_MAINNET_GENESIS", "Genesis hash of Solana mainnet, the identity word of the profile.", SOLANA_MAINNET_GENESIS),
            array("TOKEN_PROGRAM", "Address of the SPL Token program.", TOKEN_PROGRAM),
            array("ASSOCIATED_TOKEN_PROGRAM", "Address of the associated token account program.", ASSOCIATED_TOKEN_PROGRAM),
            array("METADATA_PROGRAM", "Address of the token metadata program.", METADATA_PROGRAM),
            array("UPGRADEABLE_LOADER", "Address of the upgradeable program loader.", UPGRADEABLE_LOADER),
        ]
    )
