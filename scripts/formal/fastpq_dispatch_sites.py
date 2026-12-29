#!/usr/bin/env python3
"""Compare the Lean linker inputs to the checked Core and dependency records.

Run FastpqDispatchSitesReplay.lean with the payment runner's LEAN_PATH.
The six archive checkers validate the retained records independently.
The program counter in a window is relative to one object's text section.
Every branch offset is relative to the beginning of its owning symbol.
The two callback address pairs and the indirect BLRs are separate from
the BL census. The unwind checker validates their object records.
"""

from __future__ import annotations

import argparse
from pathlib import Path

import fastpq_dispatch_digest as digest
import fastpq_dispatch_iterator as iterator
import fastpq_dispatch_provider as provider
import fastpq_dispatch_unwind as unwind
from fastpq_dispatch_iterator import caller

native = caller.native
require = native.require


def expected() -> list[str]:
    """Join the six record sets by symbol, including cross-object calls."""
    rows: list[str] = []

    def window(owner: str, base: int, pc: int, words: tuple[int, ...],
               calls: tuple[tuple[int, str], ...], names: dict[str, str]) -> None:
        require(pc >= base and (pc - base) % 4 == 0, f"invalid window for {owner}")
        rows.append(f"window {owner} {pc} " + " ".join(map(str, words)))
        slots = tuple(i for i, word in enumerate(words) if word >> 26 == 37)
        require(slots == tuple(i for i, _ in calls), f"missing or repeated BL in {owner}")
        for index, target in calls:
            require(words[index] == 0x94000000, f"unexpected BL addend in {owner}")
            offset = pc - base + 4 * index
            rows.append(f"call {owner} {offset} {names.get(target, target)} {words[index]}")

    for owner in ("direct", "profile"):
        entry = native.RETAINED[owner]
        ((start, words),) = entry.words
        require(start == 0 and entry.size == 4 * len(words), f"incomplete {owner}")
        window(owner, entry.pc, entry.pc, words, entry.calls, {})

    aliases = {"entry": "direct", "catch": "catchUnwind", "next": "enumerateNext"}
    caller.direct_resume(caller.RETAINED)
    for part in caller.RETAINED.values():
        base = caller.SYMBOLS[part.owner][0]
        window(part.owner, base, part.pc, part.words, part.calls, aliases)

    # The four Core imports are defined in separate dependency objects.
    # sliceGet and its callee share a codegen unit in the data model.
    imports = {target for part in caller.GUARD_REGIONS.values()
               for _, target in part.calls if target in caller.EXTERNAL}
    require(provider.RETAINED.keys() == imports | {"sliceIndex"}, "wrong guard provider set")
    for key, part in provider.RETAINED.items():
        pc, size, symbol = provider.SYMBOLS[key]
        require(part.owner == key and pc == part.pc and size == 4*len(part.words),
                f"incomplete guard provider {key}")
        if key in imports:
            require(caller.EXTERNAL[key] == symbol, f"wrong provider symbol for {key}")
        window(key, pc, part.pc, part.words, part.calls, {})

    # The digest setup and the existing selector branches share an owner.
    # All three equality wrappers call the same external memcmp symbol.
    for symbol in ("origin", "entryHash"):
        require(digest.SYMBOLS[symbol] == caller.SYMBOLS[symbol],
                f"wrong digest selector symbol {symbol}")
    require(digest.EXTERNAL == {"memcmp": "_memcmp"}, "wrong digest comparison import")
    neighbors = {
        "entryPrep": ("originRejected", "originEntryHash"),
        "callPrep": ("originEntryHash", "originCallHash"),
        "txPrep": ("originCallHash", "originTxHash"),
    }
    helpers = {target for part in digest.RETAINED.values() for _, target in part.calls
               if target != "txHash" and target not in digest.EXTERNAL}
    require(digest.RETAINED.keys() == helpers | neighbors.keys(), "wrong digest window set")
    for key, part in digest.RETAINED.items():
        if key in neighbors:
            left, right = (caller.RETAINED[name] for name in neighbors[key])
            require(part.owner == left.owner == right.owner == "origin"
                    and left.pc + 4 * len(left.words) == part.pc
                    and part.pc + 4 * len(part.words) == right.pc,
                    f"misplaced digest setup {key}")
            base = caller.SYMBOLS["origin"][0]
        else:
            base, size, _ = digest.SYMBOLS[key]
            require(part.owner == key and base == part.pc and size == 4 * len(part.words),
                    f"incomplete digest helper {key}")
        window(part.owner, base, part.pc, part.words, part.calls, {})

    # Join mangled destinations to the actual owner of each data-model region.
    names = {part.owner: key for key, part in iterator.RETAINED.items()
             if key not in iterator.CORE_KEYS}
    names[iterator.PANIC] = "panicOverflow"
    for key, part in iterator.RETAINED.items():
        if key in iterator.CORE_KEYS:
            base, _, meter = caller.SYMBOLS["meter"]
            require(part.owner == meter, f"wrong owner for {key}")
            window("meter", base, part.pc, part.words, part.calls, names)
        else:
            window(key, part.pc, part.pc, part.words, part.calls, names)

    callbacks = ((23, unwind.PAGE21, "doCall"), (24, unwind.PAGEOFF12, "doCall"),
                 (25, unwind.PAGE21, "doCatch"), (26, unwind.PAGEOFF12, "doCatch"))
    for key, part in unwind.RETAINED.items():
        base, size, _ = unwind.SYMBOLS[part.owner]
        require(base == part.pc and size == 4*len(part.words), f"incomplete {key}")
        require(part.pages == (callbacks if key == "catching" else ()),
                f"unexpected callback address relocations in {key}")
        window(part.owner, base, part.pc, part.words, part.calls, {})
    return rows


def check(text: str) -> None:
    """Require exact words and relocation identities with their multiplicity."""
    actual = text.splitlines()
    want = expected()
    if sorted(actual) != sorted(want):
        missing = next((row for row in want if row not in actual), None)
        raise ValueError(f"Lean linker inputs differ, expected {missing or 'exact row counts'}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lean", type=Path, required=True, help="output of FastpqDispatchSitesReplay.lean")
    args = parser.parse_args()
    text = args.lean.read_text(encoding="utf-8")
    check(text)
    windows = [line.split() for line in text.splitlines() if line.startswith("window ")]
    calls = [line.split() for line in text.splitlines() if line.startswith("call ")]
    words = sum(len(row) - 3 for row in windows)
    copies = sum(row[3] == "memcpy" for row in calls)
    comparisons = sum(row[3] == "memcmp" for row in calls)
    print(f"Matched {len(windows)} windows, {words} arm64 words and all {len(calls)} "
          f"owner-relative BL sites, including {copies} memcpy and {comparisons} memcmp calls.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(error) from error
