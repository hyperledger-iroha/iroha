"""Independent identifier derivation circuit for the public RAM-LFE test vector.

The driver supplies the archived Python FAEST and Keccak references. This code
is for correctness tests only and must never receive production secrets.
"""

import hashlib
import hmac
import struct

import ballot
import faest
import zk_semantic_profile_reference as norito
from ram_lfe_derivation_packing import coefficients


WITNESS_BITS = 268_032
EMITTED = 268_610
RATE = 104
KEY_DOMAIN = b"iroha.ram_lfe.v1.identifier_key"
OUTPUT_DOMAIN = b"iroha.ram_lfe.v1.ordered_output"
OUTPUT_SCHEMA = "iroha_crypto::ram_lfe::RamLfeOrderedOutputInputV1"
IDENTIFIER_DOMAIN = b"iroha.ram_lfe.v1.identifier"
PACKED_DOMAIN = b"iroha.ram_lfe.v1.affine_packed_plaintext"


def _constants(B, data):
    return [B.const(bit) for bit in faest.bits_of(data)]


def _output_message(B, blind, slots):
    """Form the ordered output commitment preimage, including its private CRC."""
    # Norito uses compact field lengths and fixed u64 counts for byte vectors.
    def prefix(size):
        return norito.varint(size + 8) + norito.u64(size)

    payload = (
        _constants(B, prefix(32))
        + blind
        + _constants(B, norito.field(norito.u16(64)) + prefix(128))
        + slots
    )
    # Reflected CRC-64/XZ over every payload bit, initially and finally
    # complemented. The checksum is little-endian in the V1 frame.
    taps = [i for i in range(64) if (0xC96C_5795_D787_0F42 >> i) & 1]
    crc = [B.const(1)] * 64
    for bit in payload:
        feedback = B.add(bit, crc[0])
        crc = crc[1:] + [B.const(0)]
        for i in taps:
            crc[i] = B.add(crc[i], feedback)
    header = (
        b"NRT0\x00\x00"
        + norito.schema_hash(OUTPUT_SCHEMA)
        + b"\x00"
        + norito.u64(len(payload) // 8)
    )
    return (
        _constants(B, OUTPUT_DOMAIN + header)
        + [B.add_const(bit, 1) for bit in crc]
        + _constants(B, b"\x02")
        + payload
    )


def _sha3_384(B, bind, message):
    """Absorb byte-aligned input and bind all 1,600 bits after each round pair."""
    rate_bits = RATE * 8
    padding = bytearray(RATE - len(message) // 8 % RATE)
    padding[0] = 0x06
    padding[-1] |= 0x80
    padded = message + _constants(B, padding)
    state = [B.const(0)] * 1600
    for start in range(0, len(padded), rate_bits):
        for i in range(rate_bits):
            state[i] = B.add(state[i], padded[start + i])
        for group in range(1, 13):
            state = [bind(bit) for bit in ballot.group_circuit(B, state, group)]
    return state[:384]


def _evaluate(B, w, statement, *, trace):
    # The first 256 bits are the backend pad. The receipt (statement[:48])
    # participates in the transcript. The remaining five fields enter here.
    key, blind, slots = w[256:640], w[640:896], w[896:1920]
    cursor = 1920
    constraints = []

    def emit(value):
        degree = ballot._deg(value)
        if degree is not None:
            if not 0 <= degree <= faest.D_ZK:
                raise ValueError("invalid derivation constraint degree")
            value = B.lift(value, faest.D_ZK - degree)
        constraints.append(value)

    def bind(value):
        nonlocal cursor
        if trace:
            w.append(value)
        wire = w[cursor]
        cursor += 1
        emit(B.add(wire, value))
        return wire

    # A scalar in 0..=256 has no bits above bit eight. When bit eight is
    # set, all eight low bits must vanish.
    for start in range(0, 1024, 16):
        for bit in slots[start + 9 : start + 16]:
            emit(bit)
        for bit in slots[start : start + 8]:
            emit(B.mul(slots[start + 8], bit))
    for secret in (key, blind):
        zero = B.const(1)
        for bit in secret:
            zero = bind(B.mul(zero, B.add_const(bit, 1)))
        emit(zero)

    packed = coefficients(B, bind, slots)
    image = _sha3_384(B, bind, _constants(B, KEY_DOMAIN) + key)
    output = _sha3_384(B, bind, _output_message(B, blind, slots))

    def pad(byte):
        mask = _constants(B, bytes([byte]) * RATE)
        for i, bit in enumerate(key):
            mask[i] = B.add(mask[i], bit)
        return mask

    function = statement[48:96]
    inner = _sha3_384(B, bind, pad(0x36) + _constants(B, IDENTIFIER_DOMAIN + function) + slots)
    identifier = _sha3_384(B, bind, pad(0x5C) + inner)
    packing = _sha3_384(B, bind, _constants(B, PACKED_DOMAIN) + blind + packed)
    for actual, expected in zip(
        image + output + identifier + packing, faest.bits_of(statement[96:]), strict=True
    ):
        emit(B.add_const(actual, expected))
    if cursor != WITNESS_BITS or len(constraints) != EMITTED:
        raise ValueError("unexpected derivation circuit dimensions")
    return constraints


def relation(B, w, statement):
    """Emit the ordered degree-seven constraints after the backend's bit checks."""
    if len(w) != WITNESS_BITS or len(statement) != 288:
        raise ValueError("invalid derivation witness or statement length")
    return _evaluate(B, w, statement, trace=False)


def vector() -> tuple[bytes, bytes]:
    """Construct the public test statement and its witness with a zero pad."""
    function = b"\x12" * 48
    key = b"\x23" * 48
    blind = b"\x34" * 32
    values = [256] * 64
    slots = struct.pack("<64H", *values)
    payload = (
        norito.field(norito.byte_vector(blind))
        + norito.field(norito.u16(len(values)))
        + norito.field(norito.byte_vector(slots))
    )
    # Check the butterfly circuit by direct interpolation on the odd powers
    # of 3 in F257. Slots 64 through 127 contribute zero.
    packed = bytearray()
    for k in range(128):
        total = sum(v * pow(3, -(2 * j + 1) * k, 257) for j, v in enumerate(values))
        packed.extend(struct.pack("<H", total * pow(128, -1, 257) % 257))
    statement = (
        b"\x45" * 48
        + function
        + hashlib.sha3_384(KEY_DOMAIN + key).digest()
        + hashlib.sha3_384(OUTPUT_DOMAIN + norito.frame(OUTPUT_SCHEMA, payload)).digest()
        + hmac.digest(key, IDENTIFIER_DOMAIN + function + slots, "sha3_384")
        + hashlib.sha3_384(PACKED_DOMAIN + blind + packed).digest()
    )
    bits = faest.bits_of(bytes(32) + key + blind + slots)
    if any(_evaluate(ballot.BitBackend(), bits, statement, trace=True)):
        raise ValueError("derivation circuit disagrees with the public test vector")
    witness = bytes(
        sum(bit << j for j, bit in enumerate(bits[i : i + 8]))
        for i in range(0, WITNESS_BITS, 8)
    )
    return statement, witness
