"""Test-only F257 slot packing for the RAM-LFE derivation replay.

Run with Python 3.11+ in this checkout to check synthetic inputs against the
direct inverse transform. The check uses the Parliament reference BitBackend,
needs no environment variables and writes no files. Use only public test data.
"""

BINDINGS = 105_712


def coefficients(B, bind, slots):
    """Pack 64 checked little-endian u16 slots into 128 little-endian u16 words.

    The upper 64 slots are zero. Each bind(value) returns a fresh constrained
    bit in the same order as the Rust packing relation.
    """
    if len(slots) != 64 * 16:
        raise ValueError("expected 1024 slot bits")

    def bits(number, width):
        return [B.const((number >> i) & 1) for i in range(width)]

    def ripple(x, y, initial=0):
        carry = B.const(initial)
        result = []
        for a, b in zip(x, y, strict=True):
            result.append(B.add(B.add(a, b), carry))
            product = B.mul(B.add(a, carry), B.add(b, carry))
            carry = bind(B.add(product, carry))
        return result + [carry]

    modulus = bits(257, 9)
    subtract = bits(1024 - 257, 10)

    def plus(a, b):
        # The sum is at most 513, so the carry selects a single subtraction.
        total = ripple(a, b)
        reduced = ripple(total, subtract)
        return [
            bind(B.add(x, B.mul(reduced[10], B.add(x, y))))
            for x, y in zip(total[:9], reduced[:9], strict=True)
        ]

    def scale(word, factor):
        result = word
        for bit in bin(factor)[3:]:  # The leading one already selects word.
            result = plus(result, result)
            if bit == "1":
                result = plus(result, word)
        return result

    def cost(factor):
        return factor.bit_length() + factor.bit_count() - 2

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
                # A cheaper negative twiddle exchanges the two outputs.
                swap = cost(257 - factor) < cost(factor)
                product = scale(words[right], 257 - factor if swap else factor)
                negative = ripple(modulus, [B.add_const(x, 1) for x in product], 1)
                a = plus(words[left], product)
                b = plus(words[left], negative[:9])
                words[left], words[right] = (b, a) if swap else (a, b)

    output = []
    for k, word in enumerate(words):
        factor = pow(128 * pow(3, k, 257), -1, 257)
        output.extend(scale(word, factor))
        output.extend(bits(0, 7))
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
