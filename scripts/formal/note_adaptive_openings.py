#!/usr/bin/env python3
"""Replay the adaptive opening translation over Fp4 using public synthetic tapes.

The two experiments share recomposed answers by construction. No commitments,
Fiat–Shamir transcript, witness, entropy source or production proof is simulated.
"""

import re
from hashlib import sha256
from pathlib import Path

P = 2**64 - 2**32 + 1
ORDER = 2**17
STRIDE = 18_294
MASK = 138
ZERO = (0, 0, 0, 0)
ONE = (1, 0, 0, 0)


def add(a, b):
    return tuple((x + y) % P for x, y in zip(a, b, strict=True))


def sub(a, b):
    return tuple((x - y) % P for x, y in zip(a, b, strict=True))


def mul(a, b):
    """Goldilocks quartic extension with U^4 = 7."""
    i, j, k, l = a
    x, y, z, w = b
    return ((i*x + 7*(j*w + k*z + l*y)) % P, (i*y + j*x + 7*(k*w + l*z)) % P,
            (i*z + j*y + k*x + 7*l*w) % P, (i*w + j*z + k*y + l*x) % P)


def power(x, n):
    out = ONE
    while n:
        if n % 2:
            out = mul(out, x)
        x = mul(x, x)
        n //= 2
    return out


def evaluate(poly, x):
    result = ZERO
    for c in reversed(poly):
        result = add(mul(result, x), c)
    return result


def interpolate(pairs):
    """Unique degree < k interpolant, padded to exactly 138 coefficients."""
    assert len(pairs) < MASK
    coeff = [ZERO] * MASK
    basis = [ONE]
    for x, y in pairs:
        denominator = evaluate(basis, x)
        inv = power(denominator, P**4 - 2)
        assert mul(denominator, inv) == ONE
        gain = mul(sub(y, evaluate(coeff[:len(basis)], x)), inv)
        for j, c in enumerate(basis):
            coeff[j] = add(coeff[j], mul(gain, c))
        basis = [sub(a, mul(x, b)) for a, b in zip([ZERO] + basis, basis + [ZERO], strict=True)]
    assert coeff[-1] == ZERO
    assert all(evaluate(coeff, x) == y for x, y in pairs)
    return coeff


def public_field(label):
    value = sha256(str(label).encode("ascii")).digest()
    return tuple(int.from_bytes(value[i:i+8], "big") % P for i in range(0, 32, 8))


def direct(x, side):
    """Distinct pointwise raw blocks with identical recomposed answers."""
    t = power(x, STRIDE)
    tail = [public_field(("block", side, x, i)) for i in range(3)]
    return [sub(public_field(("sum", x)), mul(t, evaluate(tail, t))), *tail]


def opened(x, tape, side):
    blocks = direct(x, side)
    t = power(x, STRIDE)
    for i, polynomial in enumerate(tape):
        mask = evaluate(polynomial, x)
        blocks[i] = add(blocks[i], mul(t, mask))
        blocks[i + 1] = sub(blocks[i + 1], mask)
    assert evaluate(blocks, t) == public_field(("sum", x))
    return blocks


def play(tapes, side):
    """An observer interleaves two calls using the complete preceding view."""
    history = sha256(b"public adaptive observer")
    root = pow(7, (P - 1) // ORDER, P)
    seen = [dict(), dict()]
    for step in range(138):
        for session in range(2):
            if step == 0:
                x = (11, 13, 17, 19)
            elif step == 50:
                x = next(iter(seen[session]))
            else:
                index = int.from_bytes(history.digest(), "big") % ORDER
                while True:
                    x = ((7 * pow(root, index, P)) % P, 0, 0, 0)
                    if x not in seen[session]:
                        break
                    index = (index + 1) % ORDER
            answer = opened(x, tapes[session], side)
            assert seen[session].setdefault(x, answer) == answer
            history.update(str((session, x, answer)).encode("ascii"))
    assert all(len(points) == 137 for points in seen)
    return seen, history.hexdigest()


def translate(tapes, view, side):
    shifted = []
    for tape, points in zip(tapes, view, strict=True):
        targets = [[], [], []]
        for x in points:
            t = power(x, STRIDE)
            delta = [sub(b, a) for b, a in zip(direct(x, 1-side), direct(x, side), strict=True)]
            d2 = delta[3]
            d1 = add(delta[2], mul(t, d2))
            d0 = add(delta[1], mul(t, d1))
            assert add(delta[0], mul(t, d0)) == ZERO
            for pairs, value in zip(targets, [d0, d1, d2], strict=True):
                pairs.append((x, value))
        shifted.append([[add(a, b) for a, b in zip(mask, interpolate(pairs), strict=True)]
                        for mask, pairs in zip(tape, targets, strict=True)])
    return shifted


def independent_rows(rows):
    """Compute rank over the base field, including the coordinates of extension outputs."""
    width = len(rows[0])
    assert all(len(row) == width for row in rows)
    pivots = {}
    for row in rows:
        for i, entry in enumerate(row):
            if entry == 0:
                continue
            if i not in pivots:
                inverse = pow(entry, -1, P)
                pivots[i] = [(inverse * c) % P for c in row[i:]]
                break
            for j, value in enumerate(pivots[i], i):
                row[j] = (row[j] - entry * value) % P
    return len(pivots)


def checked_trace_geometry(base):
    """Exclude the first health block from the available trace randomness."""
    driver = (base / "proof_managed_note_stark.rs").read_text()
    field = (base / "transparent_stark.rs").read_text()
    health = (base / "prover_randomness.rs").read_text()
    inventory = (base / "proof_managed_note_stark/mask_inventory.rs").read_text()
    aggregate = (base / "aggregate_stark.rs").read_text()

    def dimension(text, name):
        match = re.search(r"const " + name + r": (?:usize|u64|u8) = ([0-9_]+);", text)
        assert match, name
        return int(match.group(1))

    prefix = (dimension(health, "HEALTH_PREFIX_BYTES_V1") + 7) // 8
    terms = 1 + dimension(driver, "PROOF_MANAGED_NOTE_MASK_DEGREE_V1")
    queries = dimension(driver, "PROOF_MANAGED_NOTE_QUERY_COUNT_V1")
    extension = dimension(field, "GOLDILOCKS_FP4_DEGREE_V1")
    cap = dimension(field, "MAX_FIELD_REJECTION_ATTEMPTS_V1")
    deep = dimension(driver, "PROOF_MANAGED_NOTE_DEEP_QUERY_COUNT_V1")
    trace = 1 << dimension(driver, "PROOF_MANAGED_NOTE_MAX_NATIVE_TRACE_LOG2_V1")
    assert (prefix, terms, queries, extension, cap, deep, trace) == (8, 976, 136, 4, 16, 1, 16384)
    assert "terms > HEALTH_PREFIX_TERMS + 2 * QUERIES + 2 * EXT * DEEP" in inventory
    assert "if point == E::ZERO {" in aggregate
    assert "for candidate in [point, point.mul_base(next_root)]" in aggregate
    assert "sample_trace_mask_v1(PROOF_MANAGED_NOTE_MASK_DEGREE_V1, rng)" in driver
    demand = 2 * (queries + extension * deep)
    assert terms - prefix > demand and ORDER == 8 * trace
    generator = dimension(field, "GOLDILOCKS_GENERATOR_V1")
    omega = pow(generator, (P - 1) // ORDER, P)
    assert pow(omega, ORDER // 2, P) == P - 1
    step = pow(omega, ORDER // trace, P)
    # The maximum independent set uses disjoint current and next positions.
    coset = [(generator * pow(omega, 16 * i, P)) % P for i in range(queries + 1)]
    points = [v for x in coset[:-1] for v in (x, x * step % P)]
    assert len(set(points + [coset[-1]])) == len(points) + 1
    z = (2, 3, 5, 7)

    def evaluations(x):
        # Coefficients zero through seven are arbitrary and held fixed.
        slope = mul(power(x, prefix), sub(power(x, trace), ONE))
        assert slope != ZERO
        for _ in range(demand + 1):
            yield slope
            slope = mul(slope, x)

    def base_row(x):
        return [value[0] for value in evaluations((x, 0, 0, 0))]

    rows = [base_row(x) for x in points]
    for point in (z, mul(z, (step, 0, 0, 0))):
        assert power(point, ORDER) != (pow(generator, ORDER, P), 0, 0, 0)
        rows.extend(map(list, zip(*evaluations(point), strict=True)))
    assert len(rows) == demand
    # One extra coordinate must still be freely prescribable at a new coset point.
    rows.append(base_row(coset[-1]))
    assert independent_rows(rows) == demand + 1
    print(f"Trace mask with {prefix} fixed terms, {terms-prefix} remaining, "
          f"{demand} independent coordinates plus one free coordinate")


def main():
    base = Path(__file__).resolve().parents[2] / "crates/iroha_core_privacy/src/privacy_engines"
    checked_trace_geometry(base)
    construction = (base / "zk_x509/composition_masking.rs").read_text()
    assert "chunks[index][self.stride + offset].add(mask.0)" in construction
    assert "chunks[index + 1][offset].sub(mask.0)" in construction
    assert "Ok((18_432, 18_294, 138))" in (base / "quotient_mask_audit.rs").read_text()
    tapes = [[[public_field((session, boundary, j)) for j in range(MASK)]
              for boundary in range(3)] for session in range(2)]
    first, digest = play(tapes, 0)
    shifted = translate(tapes, first, 0)
    second, again = play(shifted, 1)
    assert (first, digest) == (second, again)
    assert translate(shifted, second, 1) == tapes
    x = next(iter(first[0]))
    raw = sub(direct(x, 0)[3], direct(x, 1)[3])
    reused = sub(opened(x, tapes[0], 0)[3], opened(x, tapes[0], 1)[3])
    fresh = sub(opened(x, tapes[0], 0)[3], opened(x, tapes[1], 1)[3])
    assert reused == raw != fresh
    print("2 interleaved attempts, 276 openings, 274 distinct attempt/point pairs")
    print("forward and inverse translations match, repeated-mask cancellation control passed")
    print("public synthetic view SHA-256", digest)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Replay checks require Python assertions; remove -O/PYTHONOPTIMIZE")
    main()
