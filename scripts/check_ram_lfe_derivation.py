#!/usr/bin/env python3
"""Reproduce the full Rust RAM-LFE identifier proof from public test inputs.

This opt-in reference uses the archived Python backend and a separate circuit.
The fixed tape is exclusively for the known-answer test. No secrets, production
keys, private files or proof inputs are accepted. Run with python3 -B.
"""

import hashlib
import struct
import sys
from pathlib import Path
from unittest.mock import patch

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

REFERENCE = Path(__file__).resolve().parents[1] / "crates/iroha_parliament_ballot_proof/tests/reference"
PREFIX = b"iroha.ram_lfe.v1.identifier_derivation.vole.faest_256s.extended\0"
# The Rust test derivation_rejects_every_changed_proof_field_on_a_real_opening
# checks this same SHA3-384 digest before verifying and mutating the proof.
EXPECTED = (
    "9536da7fc229ccca2c25f0eb7790bf29d4f6e64f24a2d17f"
    "3723329e69f824bb116b16598d03967fa7bda63888d1eef6"
)


def aes_blocks(key, iv, tweak, length):
    """Batch the reference PRG's AES block calls for the 61,440 leaves."""
    # The first and last little-endian words wrap independently. AES here
    # evaluates the block primitive over the explicitly constructed counters.
    base, middle, high = struct.unpack("<I8sI", iv)
    suffix = middle + struct.pack("<I", (high + tweak) % (1 << 32))
    blocks = b"".join(
        struct.pack("<I", (base + i) % (1 << 32)) + suffix
        for i in range((length + 15) // 16)
    )
    aes = Cipher(algorithms.AES(key), modes.ECB()).encryptor()
    return (aes.update(blocks) + aes.finalize())[:length]


def check_prg(reference):
    """Exercise both word overflows, partial blocks and the full column."""
    key = bytes(range(32))
    iv = b"\xfe\xff\xff\xff" + bytes(range(8)) + b"\xff" * 4
    for length in (1, 16, 64, 144, 44_749):
        args = key, iv, 1 << 31, length
        assert aes_blocks(*args) == reference(*args)


def parameters(faest, statement):
    """Bind the full statement and Booleanity-inclusive dimensions."""
    p = faest.Params("faest_256s")
    p.extended = True
    p.prefix = PREFIX
    p.ell = 357_872
    p.ell_hat = p.ell + faest.N_MASK * p.d0
    p.C = p.ell + 358_450
    assert p.L == 61_440 and p.sig_bytes == 995_086
    assert len(statement) == 288
    header = struct.pack("<QQQ", p.ell, p.C, len(statement))
    return p, faest.H2(256, 0, header + statement, 64, PREFIX)


def reproduce(faest, relation, statement, witness):
    """Build the extended proof using the fixed, public test tape."""
    p, mu = parameters(faest, statement)
    assert len(witness) * 8 == p.ell and witness[:32] == bytes(32)
    pad, root, iv_pre, salt = (bytes([n]) * k for n, k in zip(range(0x51, 0x55), (32, 32, 16, 32)))
    witness = pad + witness[32:]
    iv = faest.H4(256, iv_pre + mu, PREFIX)
    with patch.object(faest, "prg_bytes", aes_blocks):
        vc = faest.vole_commit(p, root, iv, salt)
    first = faest.chall1_of(p, mu, vc["com"], vc["cs"], vc["c_mult"], iv_pre, salt)

    def encode(elements):
        return b"".join(p.F.to_bytes(x) for x in elements)

    def hashed(values, masks):
        return encode(faest.vole_hash(p.F, first, values + masks[:6], masks[6:]))

    u = vc["u"].to_bytes(len(witness), "little")
    masked = bytes(x ^ y for x, y in zip(witness, u))
    u_hash = hashed(faest.bits_of(u), vc["ubar"])
    v_hash = hashed(vc["V"], vc["vbar"])
    second = faest.H2(256, 2, first + u_hash + v_hash + masked, 104, PREFIX)
    coefficients, count = faest.zk_prove(
        p, faest.bits_of(witness), vc["V"], vc["ubar"], vc["vbar"], second,
        lambda backend, wires: relation(backend, wires, statement),
    )
    assert count == p.C
    polynomial = encode(coefficients)
    for counter in range(1 << 20):
        ctr = counter.to_bytes(4, "little")
        challenge = faest.H2(256, 3, second + polynomial + ctr, 32, PREFIX)
        indices = faest.decode_all_chall3(p, int.from_bytes(challenge, "little"))
        if indices is None:
            continue
        opening = faest.bavc_open(p, vc["decom"], indices)
        if opening is not None:
            corrections = b"".join(x.to_bytes(len(witness), "little") for x in vc["cs"])
            return b"".join((
                corrections, faest.serialize_cm(p, vc["c_mult"]), u_hash, masked,
                polynomial[32:], opening, challenge, iv_pre, salt, ctr,
            ))
    raise AssertionError("fixed test tape exhausted its counter range")


def check_opening(faest, relation, statement, proof):
    """Reconstruct the verifier transcript from public bytes alone."""
    p, mu = parameters(faest, statement)
    fields = faest.parse_signature(p, proof)
    assert fields is not None
    challenge = int.from_bytes(fields["chall3"], "little")
    assert challenge < 1 << p.nd
    iv = faest.H4(256, fields["iv_pre"] + mu, PREFIX)
    with patch.object(faest, "prg_bytes", aes_blocks):
        opening = faest.vole_reconstruct(
            p, challenge, fields["decom_i"], fields["cs"], fields["c_mult"], iv,
            salt=fields["salt"],
        )
    assert opening is not None
    first = faest.chall1_of(
        p, mu, opening["com"], fields["cs"], fields["c_mult"], fields["iv_pre"], fields["salt"]
    )
    rows, masks, delta = opening["Q"], opening["qbar"], opening["delta"]
    q = faest.vole_hash(p.F, first, rows + masks[:6], masks[6:])
    u_hash = fields["u_t_b"]
    v_hash = b"".join(
        p.F.to_bytes(value ^ p.F.mul(delta, int.from_bytes(u_hash[i:i + 32], "little")))
        for i, value in zip(range(0, 128, 32), q, strict=True)
    )
    masked = fields["d"].to_bytes(p.ell // 8, "little")
    second = faest.H2(256, 2, first + u_hash + v_hash + masked, 104, PREFIX)
    head = faest.zk_verify(
        p, fields["d"], rows, masks, second, delta, fields["at_tail"],
        lambda backend, wires: relation(backend, wires, statement),
    )
    polynomial = b"".join(p.F.to_bytes(x) for x in [head, *fields["at_tail"]])
    assert faest.H2(256, 3, second + polynomial + fields["ctr"], 32, PREFIX) == fields["chall3"]


def main():
    if not __debug__:
        raise SystemExit("reference checks require Python assertions")
    for line in (REFERENCE / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split()
        if hashlib.sha256((REFERENCE / name).read_bytes()).hexdigest() != digest:
            raise SystemExit(f"archived reference checksum mismatch for {name}")
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(REFERENCE))
    import faest
    from ram_lfe_derivation_relation import relation, vector

    check_prg(faest.prg_bytes)
    statement, witness = vector()
    print("Checked the derivation trace and AES counters. Replaying the proof.", flush=True)
    proof = reproduce(faest, relation, statement, witness)
    assert len(proof) == 995_086
    digest = hashlib.sha3_384(proof).hexdigest()
    assert digest == EXPECTED, digest
    print(f"Matched the Rust identifier proof ({len(proof):,} bytes, SHA3-384 {digest}).", flush=True)
    check_opening(faest, relation, statement, proof)
    print("Verified the proof from the public statement and proof bytes.")


if __name__ == "__main__":
    main()
