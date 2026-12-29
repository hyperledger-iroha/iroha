"""Exhaustive small-field test of dependent raw coefficients and guarded wire pads."""

from collections import Counter
from itertools import product

P = 5
FIELD = range(P)
BETA = 2, 3


def evaluate(witness, wire_pad, x, y):
    """One selector active at 00, three inactive rows, wire pad at 11."""
    wire = (x * (1 - y) * witness + (1 - x) * y * witness**2 + x * y * wire_pad) % P
    return wire, ((1 - x) * (1 - y) * wire) % P


def coefficients(values):
    """Recover degrees 0, 1, 2 from the first three samples."""
    z, a, b = values[:3]
    hi = ((b - 2 * a + z) * pow(2, -1, P)) % P
    lo = (a - z - hi) % P
    assert all((z + x * lo + x**2 * hi) % P == values[x] for x in FIELD)
    return z, lo, hi


def challenge(packet):
    if len(packet) == 2:
        return (packet[0] + 2 * packet[1] + 3) % P
    return (challenge(packet[:2]) * packet[2] + 3 * packet[3] + 4) % P


def emit(witness, pads):
    """Send coefficients, draw challenges and emit the one wire evaluation."""
    u = pads[-1]
    points, packet = [], []
    y = carry = 0
    for i, beta in enumerate(BETA):
        if i == 0:
            samples = [
                ((1 - BETA[1]) * evaluate(witness, u, x, 0)[1]
                 + BETA[1] * evaluate(witness, u, x, 1)[1]) % P
                for x in FIELD
            ]
        else:
            samples = [evaluate(witness, u, points[0], x)[1] for x in FIELD]
        z, lo, hi = coefficients(samples)
        assert (z + beta * (lo + hi) + carry) % P == y
        a, b = pads[2 * i:2 * i + 2]
        m, n = (lo + a) % P, (hi + b) % P
        packet.extend((m, n))
        r = challenge(packet)
        if r in (0, 1):
            return None
        points.append(r)
        y = (y + m * (r - beta) + n * (r**2 - beta)) % P
        carry = (carry + a * (r - beta) + b * (r**2 - beta)) % P
        assert y == (samples[r] + carry) % P
    wire, gate = evaluate(witness, u, *points)
    assert wire == (evaluate(witness, 0, *points)[0] + points[0] * points[1] * u) % P
    assert y == (gate + carry) % P
    return (*packet, wire)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    expected = {
        msg for msg in product(FIELD, repeat=5)
        if challenge(msg[:2]) not in (0, 1) and challenge(msg[:4]) not in (0, 1)
    }
    assert len(expected) == (P - 2)**2 * P**3
    for witness in FIELD:
        counts = Counter(emit(witness, pads) for pads in product(FIELD, repeat=5))
        assert counts.pop(None) == P**5 - len(expected)
        assert counts == Counter(expected)
    print(f"witnesses={P} pad_tapes_each={P**5} guarded_each={len(expected)} "
          f"aborts_each={P**5-len(expected)} complete_fiber_size=1")


if __name__ == "__main__":
    main()
