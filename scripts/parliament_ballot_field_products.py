#!/usr/bin/env python3
"""Count every field product of one ballot proof verification, exactly.

Prerequisites: Python 3.11+. Nothing is read, built or run and no file is written.
The standard output is one JSON report.

`Evaluator` repeats `quicksilver/verifier.rs` on the degrees of the keys. Degrees
come from the relation alone, never from a witness, a proof byte or a field value.
`relation` emits the constraints of `vote.rs`, `registration.rs`, `selector.rs` and
`keccak_relation.rs` in their order. Only the multiplexer reads public data: which
columns of the sealed list hold a set bit. Without a list, every column does, which
is the largest count for the number of seats.

`verification` adds the products of the tree, the universal hashes and the final
evaluation. `word_products` prices them for the AArch64 and x86-64 kernels of
`field/accel.rs`. `parliament_ballot_site_counts.py` compares that number with the
instructions that a finished worker executed.

    parliament_ballot_field_products.py [--role vote] [--seats 1000]
"""
from __future__ import annotations

import argparse
from collections import Counter
from functools import cache
import json

DEGREE, BLOCK = 7, 8                     # quicksilver.rs DEGREE, universal_hash.rs BLOCK
ROUNDS, GROUPS, STATE = 24, 11, 1600     # keccak_relation.rs
SELECTORS, GROUP, COLUMNS = 32, 8, 1024  # selector.rs, one column per commitment bit
SECRET = range(160, 160 + 384)           # layout.rs SECRET_STATE_OFFSET, SECRET_BITS
OUTPUTS = {"registration": (1024, 512), "vote": (1024, 1024, 512)}
WITNESS_BITS = {"registration": 35840, "vote": 53504}
ROW = {"candidate": 6367, "comparator": 61418}  # revealed leaves, one leaf hash each
RHO = ((0, 36, 3, 41, 18), (1, 44, 10, 45, 2), (62, 6, 43, 15, 61), (28, 55, 25, 21, 56), (27, 20, 39, 8, 14))


def source_of() -> list[int]:
    """`keccak_relation::linear_source`: the bit that rho and pi move to each place."""
    source = [0] * STATE
    for y in range(5):
        for x in range(5):
            from_x, from_y = (x + 3 * y) % 5, x
            for z in range(64):
                source[64 * (x + 5 * y) + z] = 64 * (from_x + 5 * from_y) + (z + 64 - RHO[from_x][from_y]) % 64
    return source


class Evaluator:
    """The verifier's evaluator on degrees. `count` holds the operations it makes.

    `dot1` is one field product with its reduction, `dotN` a sum of N products with
    one reduction, `word` a product with a 64-bit word and `bit` a masked addition.
    """

    def __init__(self) -> None:
        self.count: Counter[str] = Counter()
        self.lift = self.waiting = self.constraints = 0

    def witness(self) -> int:
        """`coordinate`: one key plus a masked multiple of Delta."""
        self.count["bit"] += 1
        return 1

    def add(self, a: int, b: int) -> int:
        """`add`, with the product of `add_aligned` when the degrees differ."""
        self.count["add"] += 1
        self.count["dot1"] += a != b
        return max(a, b)

    def add_bit(self, a: int) -> int:
        """`add_bit`: a masked power of Delta."""
        self.count["bit"] += 1
        return a

    def mul(self, a: int, b: int) -> int:
        """`mul`."""
        if a + b > DEGREE:
            raise ValueError("degree overflow")
        self.count["dot1"] += 1
        return a + b

    def mul_add(self, a: int, b: int, c: int) -> int:
        """`mul_add`: one reduction unless the addend has the larger degree."""
        if a + b > DEGREE:
            raise ValueError("degree overflow")
        if a + b < c:
            return self.add(self.mul(a, b), c)
        self.count["dot1" if a + b == c else "dot2"] += 1
        return a + b

    def constrain(self, degree: int) -> None:
        """`constrain`: wait for a full block or another power of Delta."""
        self.constraints += 1
        lift = DEGREE - degree
        if lift != self.lift or self.waiting == BLOCK:
            self.flush()
            self.lift = lift
        self.waiting += 1

    def flush(self) -> None:
        """`flush`, then `ZkHasher::update_scaled` for the waiting keys."""
        blocks, rest = divmod(self.waiting, BLOCK)
        self.count.update({"dot7": blocks, "word": BLOCK * blocks + rest, "dot2": 2 * blocks, "dot1": 2 * rest})
        self.waiting = 0


def transitions(cs: Evaluator, outputs: int) -> list[int]:
    """`emit_transitions`: twenty-four rounds with a committed state after every second one."""
    source = source_of()
    state = [cs.witness() if t in SECRET else 0 for t in range(STATE)]
    for number in range(ROUNDS):
        parity = []
        for i in range(320):
            low = cs.add(cs.add(state[i], state[i + 320]), state[i + 640])
            parity.append(cs.add(cs.add(low, state[i + 960]), state[i + 1280]))
        column = [cs.add(parity[64 * ((x + 4) % 5) + z], parity[64 * ((x + 1) % 5) + (z + 63) % 64])
                  for x in range(5) for z in range(64)]
        theta = [cs.add(state[t], column[t % 320]) for t in range(STATE)]
        for t in range(outputs if number == ROUNDS - 1 else STATE):
            z, lane = t % 64, t // 64
            x, row = lane % 5, lane - lane % 5
            state[t] = cs.mul_add(cs.add_bit(theta[source[64 * (row + (x + 1) % 5) + z]]),
                                  theta[source[64 * (row + (x + 2) % 5) + z]], theta[source[t]])
        # iota adds the public bits of the round constant.
        cs.count["bit"] += CONSTANT_BITS[number]
        if number % 2 and number != ROUNDS - 1:
            for t in range(STATE):
                cs.constrain(cs.add(cs.witness(), state[t]))
                state[t] = 1
    return state[:outputs]


# Set bits of the round constants of Keccak-f[1600].
CONSTANT_BITS = (1, 3, 5, 3, 5, 2, 5, 4, 3, 2, 4, 3, 6, 5, 5, 4, 3, 2, 3, 4, 5, 3, 2, 4)


def selectors(cs: Evaluator, seats: int) -> int:
    """`emit_selectors`: one-hot checks, then one product for each seat. Returns their degree."""
    for _ in range(2):
        prefix = 0
        for _ in range(SELECTORS):
            selector = cs.witness()
            cs.constrain(cs.mul(selector, prefix))
            prefix = cs.add(prefix, selector)
        cs.constrain(cs.add_bit(prefix))
    total = 0
    for _ in range(seats):
        product = cs.mul(cs.witness(), cs.witness())
        total = cs.add(total, product)
    cs.constrain(cs.add_bit(total))
    return product


def multiplex(cs: Evaluator, seats: int, product: int, entries: bytes | None) -> list[int]:
    """`multiplex`: sums over every subset of eight products, then one sum per output bit."""
    begun = 0  # The columns that hold a product. The others are still the constant 0.
    for first in range(0, seats, GROUP):
        size = min(GROUP, seats - first)
        cs.count["add"] += (1 << size) - 1 - size  # all of one degree
        used = (1 << COLUMNS) - 1
        if entries is not None:
            used = 0
            for index in range(first, first + size):
                used |= int.from_bytes(entries[128 * index:128 * index + 128], "little")
        # `add` in every used column. Only the first one of a column joins two degrees.
        cs.count.update({"add": used.bit_count(), "dot1": (used & ~begun).bit_count()})
        begun |= used
    return [product if begun >> t & 1 else 0 for t in range(COLUMNS)]


def booleanity(cs: Evaluator, bits: int) -> None:
    """`Verifier::booleanity`: key * (key + Delta) for every witness bit."""
    for _ in range(bits):
        key = cs.witness()
        cs.count.update({"add": 1, "dot1": 1})
        cs.constrain(2 * key)


@cache
def replay(step, lift: int, waiting: int, *arguments) -> tuple[Evaluator, object]:
    """Run one step from an evaluator that holds `waiting` keys of one lift."""
    cs = Evaluator()
    cs.lift, cs.waiting = lift, waiting
    return cs, step(cs, *arguments)


def repeat(cs: Evaluator, step, *arguments):
    """`step(cs, ...)`. What a step adds depends on the evaluator only through its waiting keys."""
    part, result = replay(step, cs.lift, cs.waiting, *arguments)
    cs.count.update(part.count)
    cs.constraints += part.constraints
    cs.lift, cs.waiting = part.lift, part.waiting
    return result


@cache
def relation(role: str, seats: int = 3, entries: bytes | None = None) -> Evaluator:
    """`Verifier::booleanity`, `Relation::emit` and the last `flush`. Callers share the result."""
    if role not in OUTPUTS or type(seats) is not int or not 3 <= seats <= 1000:
        raise ValueError("seats must be in 3..=1000 and the role known")
    if entries is not None and (role != "vote" or len(entries) != 128 * seats):
        raise ValueError("list does not have one commitment for each seat")
    cs = Evaluator()
    repeat(cs, booleanity, WITNESS_BITS[role])
    if role == "vote":
        product = selectors(cs, seats)
    for index, outputs in enumerate(OUTPUTS[role]):
        state = repeat(cs, transitions, outputs)
        if role == "vote" and index == 0:
            for output, chosen in zip(state, multiplex(cs, seats, product, entries), strict=True):
                cs.constrain(cs.add(output, chosen))
        else:
            for output in state:
                cs.constrain(cs.add_bit(output))
    cs.flush()
    return cs


def verification(row: str, role: str, seats: int = 3, entries: bytes | None = None) -> dict[str, dict[str, int]]:
    """Field products of `proof::verify` up to the final comparison, by phase."""
    if row not in ROW:
        raise ValueError("unknown row")
    evaluator = relation(role, seats, entries)
    blocks, rest = divmod(WITNESS_BITS[role], BLOCK)
    return {
        # leaf_hash: one key by the tripled hash key, then the affine check is an addition.
        "leaf_hashes": {"tripled": ROW[row]},
        # VoleHasher::new, update_bytes over Q, six mask keys and finalize.
        "vole_hash": {"dot1": 4 * (BLOCK - 1) + 4 * (rest + 6) + 4, "dot8": 4 * blocks, "word": 8 * blocks + rest + 6},
        "d_tilde": {"dot1": 4},
        # Verifier::new raises Delta to the seventh power. ZkHasher::new has two points.
        "powers": {"dot1": DEGREE + 2 * (BLOCK - 1)},
        "relation": {name: n for name, n in sorted(evaluator.count.items()) if name not in ("add", "bit") and n},
        # Verifier::finish: six mask keys, two products of ZkHasher::finalize, six coefficients.
        "finish": {"dot1": 6 + 2 + 6},
    }


def word_products(phases: dict[str, dict[str, int]]) -> int:
    """64-bit carry-less products of the vector kernels.

    A field product has sixteen, which `dotN` adds up before five more reduce the
    sum. A product with one word has four and one to reduce it. The tripled field
    has no reduction kernel: its 4 by 12 words are reduced with shifts.
    """
    total = 0
    for phase in phases.values():
        for name, amount in phase.items():
            total += amount * (5 if name == "word" else 48 if name == "tripled" else 16 * int(name[3:]) + 5)
    return total


def scalar_word_products(phases: dict[str, dict[str, int]]) -> int:
    """64-bit carry-less products of the shared limb schedule, which reduces with shifts."""
    return sum(amount * (4 if name == "word" else 48 if name == "tripled" else 16 * int(name[3:]))
               for phase in phases.values() for name, amount in phase.items())


@cache
def maximum(row: str = "candidate", role: str = "vote") -> int:
    """The largest number of vector word products for any admitted list.

    Every operation of the evaluator depends on the number of seats and on which
    list columns are used. More seats or more used columns only add operations.
    """
    return word_products(verification(row, role, 1000 if role == "vote" else 3))


def main(argv: list[str] | None = None) -> int:
    """Print the counts of the largest list for one size."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--row", choices=ROW, default="candidate")
    parser.add_argument("--role", choices=OUTPUTS, default="vote")
    parser.add_argument("--seats", type=int, default=1000)
    args = parser.parse_args(argv)
    phases = verification(args.row, args.role, args.seats)
    evaluator = relation(args.role, args.seats)
    print(json.dumps({"phases": phases, "evaluator": dict(sorted(evaluator.count.items())),
                      "constraints": evaluator.constraints, "vector_word_products": word_products(phases),
                      "scalar_word_products": scalar_word_products(phases)}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
