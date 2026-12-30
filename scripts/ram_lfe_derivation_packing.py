"""Test-only F257 slot packing for the RAM-LFE derivation replay.

Run with Python 3.11+ in this checkout to check synthetic inputs against the
direct inverse transform. The check uses the Parliament reference BitBackend,
needs no environment variables and writes no files. Use only public test data.
"""

BINDINGS = 15_872


def coefficients(B, bind, slots):
    """Pack 64 checked little-endian u16 slots into 128 little-endian u16 words.

    The upper 64 slots are zero. Each bind(value) returns a fresh constrained
    bit in the same order as the Rust packing relation.
    """
    if len(slots) != 64 * 16:
        raise ValueError("expected 1024 slot bits")

    def scale(word, factor):
        # The four indicators on the bottom pair share one bound product.
        # Extending them to six bits leaves two degrees for the high pair.
        x, y = word[:2]
        xy = bind(B.mul(x, y))
        indicators = [
            B.add_const(B.add(B.add(x, y), xy), 1), B.add(x, xy), B.add(y, xy), xy
        ]
        for bit in word[2:6]:
            indicators = [
                B.mul(v, B.add_const(bit, negate))
                for negate in (1, 0) for v in indicators
            ]
        selected = [B.const(0)] * 9
        for block in range(4):
            high = B.mul(
                B.add_const(word[6], 1 ^ (block & 1)),
                B.add_const(word[7], 1 ^ (block >> 1)),
            )
            for i in range(9):
                row = B.const(0)
                for index, indicator in enumerate(indicators):
                    product = ((block * 64 + index) * factor) % 257
                    if product >> i & 1:
                        row = B.add(row, indicator)
                selected[i] = B.add(selected[i], B.mul(high, row))
        # At the last field element, the eight-bit table supplies zero.
        for i in range(9):
            if ((-factor % 257) >> i) & 1:
                selected[i] = B.add(selected[i], word[8])
        return [bind(value) for value in selected]

    def combine(a, b, subtract):
        # Commit the carry every three bits. A borrow in subtraction
        # increments the low byte. A sum above 256 decrements it.
        raw = []
        carry = B.const(subtract)
        for i, (x, y) in enumerate(zip(a, b, strict=True), 1):
            y = B.add_const(y, subtract)
            pair = B.add(x, y)
            raw.append(B.add(pair, carry))
            carry = B.add(B.mul(x, y), B.mul(pair, carry))
            if i % 3 == 0:
                carry = bind(carry)

        prefix = [B.const(1)]
        for i, bit in enumerate(raw[:8], 1):
            same = B.mul(prefix[-1], B.add_const(bit, 1 - subtract))
            prefix.append(bind(same) if i in (3, 6) else same)
        if subtract:
            adjust = B.add_const(carry, 1)
            high = bind(B.add(B.mul(adjust, prefix[8]), B.mul(carry, raw[8])))
        else:
            high = bind(B.mul(raw[8], prefix[8]))
            adjust = B.add(B.add(raw[8], carry), high)
        low = [bind(B.add(raw[i], B.mul(adjust, prefix[i]))) for i in range(8)]
        return low + [high]

    # Reversing seven index bits pairs each supplied slot with a zero.
    # The first butterfly therefore copies that slot to both outputs.
    words = []
    for index in range(64):
        start = 16 * int(f"{index:06b}"[::-1], 2)
        words.extend([slots[start : start + 9]] * 2)

    for length in (4, 8, 16, 32, 64, 128):
        half = length // 2
        for start in range(0, 128, length):
            for j in range(half):
                left, right = start + j, start + j + half
                factor = pow(3, -j * (256 // length), 257)
                product = scale(words[right], factor)
                a = words[left]
                words[left] = combine(a, product, 0)
                words[right] = combine(a, product, 1)

    output = []
    for k, word in enumerate(words):
        factor = pow(128 * pow(3, k, 257), -1, 257)
        output.extend(scale(word, factor))
        output.extend([B.const(0)] * 7)
    return output


def _self_test():
    import sys
    from pathlib import Path

    root = Path(__file__).resolve().parents[1]
    sys.path.insert(0, str(root / "crates/iroha_parliament_ballot_proof/tests/reference"))
    from ballot import BitBackend

    # Evaluate all 64 basis vectors and two dense vectors in parallel.
    cases = [[int(i == j) for j in range(64)] for i in range(64)]
    cases += [[0, 1, 255, 256] * 16, [(79 * j + 101) % 257 for j in range(64)]]
    slots = [
        sum(((case[j] >> bit) & 1) << n for n, case in enumerate(cases))
        for j in range(64) for bit in range(16)
    ]
    count = 0

    def bind(bit):
        nonlocal count
        count += 1
        return bit

    output = coefficients(BitBackend(len(cases)), bind, slots)
    if count != BINDINGS or len(output) != 2048:
        raise AssertionError((count, len(output)))
    for k in range(128):
        weights = [pow(3, -(2 * j + 1) * k, 257) for j in range(64)]
        for n, case in enumerate(cases):
            expected = sum(v * w for v, w in zip(case, weights)) * pow(128, -1, 257) % 257
            actual = sum(((output[16 * k + bit] >> n) & 1) << bit for bit in range(16))
            if actual != expected:
                raise AssertionError((n, k, actual, expected))


if __name__ == "__main__":
    import argparse

    argparse.ArgumentParser(description=__doc__).parse_args()
    _self_test()
    print("F257 packing matched the direct inverse transform for 66 vectors.")
