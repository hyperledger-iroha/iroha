"""Recognize the two bmul64 halves of a compiled ARM64 scalar field product."""
from __future__ import annotations

from collections import Counter
import re

if __package__:
    from . import parliament_ballot_worker_image as image
else:
    import parliament_ballot_worker_image as image

require = image.require
MASKS = tuple(0x1111111111111111 << bit for bit in range(4))
WORD = re.compile(r"x(?:[0-9]|[12][0-9]|30)")


def combine(op: str, *values: tuple) -> tuple:
    """Ignore register allocation, operand order and XOR/OR tree balancing, keeping duplicates."""
    terms = []
    for value in values:
        if op in ("eor", "orr") and value[0] == op:
            terms.extend(value[1:])
        else:
            terms.append(value)
    require(len(terms) <= 4, "unexpected scalar reduction width")
    return (op, *sorted(terms))


def half(left: tuple, right: tuple) -> tuple:
    """The four residue classes in iroha_zkp_vole::field::bmul64."""
    return combine("orr", *(
        ("and", mask, combine("eor", *(
            combine("mul", ("and", MASKS[i], left), ("and", MASKS[(k - i) % 4], right))
            for i in range(4))))
        for k, mask in enumerate(MASKS)))


def product_site(binary: image.Image, function: image.Function, head: int) -> int:
    """Check a whole straight-line product, including the invariant limb and both output words.

    A breakpoint is charged once per inner iteration, never extrapolated from
    an assumed trip count. This checks the work, not the backing array indices.
    """
    body = function.blocks[head]
    parents = {start for start, edges in function.edges.items() if head in edges}
    require(head in parents and len(parents) == 2 and head not in function.pads
            and head != function.start, "unexpected scalar loop entry")
    setup = function.blocks[(parents - {head}).pop()]
    reversals = [i for i, pc in enumerate(setup) if binary.code[pc][0] == "rbit"]
    require(len(reversals) == 1 and setup[-1] + 4 == head, "missing scalar invariant")
    setup = setup[reversals[0]:]
    operations = Counter(binary.code[pc][0] for pc in body)
    require(operations == Counter(ldr=2, rbit=2, mul=32, add=2, eor=26, orr=6,
                                  **{"and": 16, "stp": 1, "cmp": 1, "b.ne": 1}),
            "unreviewed scalar product block")
    require([binary.code[pc][0] for pc in body[-6:]] == ["eor", "ldr", "eor", "stp", "cmp", "b.ne"],
            "unexpected scalar loop exit")
    outputs = image.split(binary.code[body[-3]][1])
    require(len(outputs) == 3 and outputs[-1].endswith("]") and outputs[0] != outputs[1],
            "unexpected scalar store")
    initial = [pc for pc in setup if binary.code[pc][0] == "ldr"]
    require(len(initial) == 1 and all(image.split(binary.code[pc][1])[0] == outputs[1]
            for pc in (initial[0], body[-5])), "unexpected scalar accumulator")
    registers = {f"x{i}": ("input", i) for i in range(31)}
    invariant = set()
    limbs = []
    for pc in setup + body[:-3]:
        op, operands = binary.code[pc]
        dst, *args = image.split(operands)
        require(WORD.fullmatch(dst) and dst not in invariant, "invalid scalar word or invariant overwrite")
        if op in ("rbit", "and", "eor", "orr", "mul"):
            sources = args[:1 if op in ("rbit", "and") else 2]
            require(all(reg in registers for reg in sources), "invalid scalar source register")
        if op in ("ldr", "add", "mov"):
            require((op == "ldr" and len(args) == 1 and args[0].endswith("]"))
                    or (op == "mov" and pc < head) or op == "add", "unexpected scalar addressing")
            value = (op, pc)
        elif op == "rbit" and len(args) == 1:
            source = registers[args[0]]
            if len(limbs) < 2:
                require(source[0] == ("input" if pc < head else "ldr") and len(limbs) == int(pc >= head),
                        "unexpected scalar limb source")
                limbs.append(source)
            value = ("rbit", source)
        elif op == "and" and len(args) == 2 and args[1].startswith("#"):
            mask = image.number(args[1])
            require(mask in MASKS, "unreviewed scalar mask")
            value = ("and", mask, registers[args[0]])
        elif op in ("eor", "orr", "mul") and len(args) >= 2:
            left, right = (registers[reg] for reg in args[:2])
            if len(args) != 2:
                require(op == "eor" and args[2:] in (["lsr #1"], ["lsr #0x1"]), "unexpected scalar shift")
                right = ("lsr1", right)
            value = combine(op, left, right)
        else:
            raise ValueError(f"unexpected scalar instruction at {pc:#x}")
        registers[dst] = value
        if pc < head and op == "and":
            invariant.add(dst)
    require(len(invariant) == 8 and len(limbs) == 2, "incomplete scalar product operands")
    low = half(*limbs)
    high = ("lsr1", ("rbit", half(*(("rbit", limb) for limb in limbs))))
    # The high output carries into the next iteration as its low accumulator.
    require(registers.get(outputs[0]) == combine("eor", ("ldr", initial[0]), low)
            and registers.get(outputs[1]) == combine("eor", ("ldr", body[-5]), high),
            "scalar product dataflow differs")
    return next(pc for pc in body if binary.code[pc][0] == "mul")


def sites(binary: image.Image, function: image.Function) -> dict[int, int]:
    """Reject partial or relocated kernels instead of counting arbitrary integer multiplies."""
    masked = {}
    for block in function.blocks.values():
        for pc in block:
            op, operands = binary.code[pc]
            if op == "and" and "#" in operands:
                last = image.split(operands)[-1]
                if last.startswith("#") and (mask := image.number(last)) in MASKS:
                    masked[pc] = mask
    # Some unrelated object readers test the high bit of each nibble.
    if set(masked.values()) <= {MASKS[3]} and not function.name.startswith("<iroha_zkp_vole::field::"):
        return {}
    products = {}
    for head, block in function.blocks.items():
        if any(binary.code[pc][0] == "mul" for pc in block):
            products[head] = product_site(binary, function, head)
            parent, = (start for start, edges in function.edges.items() if head in edges and start != head)
            for part, n in ((function.blocks[parent], 2), (block, 4)):
                seen = Counter(masked.pop(pc) for pc in part if pc in masked)
                require(seen == dict.fromkeys(MASKS, n), "inconsistent scalar masks")
    require(not masked, "unaccounted scalar masks")
    return products
