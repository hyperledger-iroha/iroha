"""Merge LLVM LCOV exports in source order, one source file at a time.

A Rust branch can begin on a different line from its expression. Keep BRDA
and DA independent: neither a missing DA nor an unevaluated condition on a
covered line is evidence of an additional line or branch execution.
"""

from collections import Counter
from contextlib import ExitStack
from heapq import merge
from itertools import groupby
from operator import itemgetter
import sys


def number(value):
    """LLVM emits unsigned decimal locations and counts."""
    if not value.isascii() or not value.isdecimal():
        raise ValueError(f"invalid LCOV number {value!r}")
    return int(value)


def sources(stream):
    """Yield LLVM's sorted SF records. The consumer reads through end_of_record."""
    previous = ""
    for row in stream:
        filename = row[3:].rstrip("\n")
        if not row.startswith("SF:") or filename <= previous:
            raise ValueError(f"expected increasing SF records, got {row!r}")
        yield filename, stream
        previous = filename
    if not previous:
        raise ValueError("empty coverage shard")


def merge_lcov(streams, output):
    """Sum exact function, line and branch keys without dropping unhit probes."""
    if not streams:
        raise ValueError("no coverage shards")
    records = merge(*(sources(stream) for stream in streams), key=itemgetter(0))
    for filename, group in groupby(records, key=itemgetter(0)):
        starts, branches = {}, {}
        functions, lines = Counter(), Counter()
        for _, stream in group:
            definitions, hits, summaries = set(), set(), set()
            seen_lines, seen_branches = set(), set()
            for row in stream:
                tag, _, value = row.rstrip("\n").partition(":")
                if tag == "FN":
                    start, name = value.split(",", 1)
                    line = number(start)
                    if not name or name in definitions or starts.setdefault(name, line) != line:
                        raise ValueError(f"conflicting function {name} in {filename}")
                    definitions.add(name)
                elif tag == "FNDA":
                    count, name = value.split(",", 1)
                    if name in hits:
                        raise ValueError(f"duplicate function count in {filename}")
                    functions[name] += number(count)
                    hits.add(name)
                elif tag == "DA":
                    line, count = value.split(",")
                    location = number(line)
                    if location in seen_lines:
                        raise ValueError(f"duplicate line in {filename}")
                    seen_lines.add(location)
                    lines[location] += number(count)
                elif tag == "BRDA":
                    line, block, branch, count = value.split(",")
                    key = number(line), number(block), number(branch)
                    if key in seen_branches:
                        raise ValueError(f"duplicate branch in {filename}")
                    seen_branches.add(key)
                    # '-' means never evaluated, distinct from evaluated but not taken.
                    if count == "-":
                        branches.setdefault(key, None)
                    else:
                        branches[key] = (branches.get(key) or 0) + number(count)
                elif tag in ("FNF", "FNH", "BRF", "BRH", "LF", "LH"):
                    # LLVM's summaries include region and instantiation accounting.
                    # Recount from the actual merged LCOV keys instead of adding totals.
                    number(value)
                    if tag in summaries:
                        raise ValueError(f"duplicate {tag} in {filename}")
                    summaries.add(tag)
                elif row.rstrip("\n") == "end_of_record":
                    break
                else:
                    raise ValueError(f"unexpected LCOV record {row!r} in {filename}")
            else:
                raise ValueError(f"truncated record for {filename}")
            if definitions != hits or len(summaries) != 6:
                raise ValueError(f"incomplete coverage data for {filename}")

        output.write(f"SF:{filename}\n")
        for name, start in starts.items():
            output.write(f"FN:{start},{name}\n")
        for name, count in functions.items():
            output.write(f"FNDA:{count},{name}\n")
        output.write(f"FNF:{len(functions)}\nFNH:{sum(map(bool, functions.values()))}\n")
        for line, count in sorted(lines.items()):
            output.write(f"DA:{line},{count}\n")
        for (line, block, branch), count in sorted(branches.items()):
            taken = "-" if count is None else count
            output.write(f"BRDA:{line},{block},{branch},{taken}\n")
        output.write(f"BRF:{len(branches)}\nBRH:{sum(map(bool, branches.values()))}\n")
        output.write(f"LF:{len(lines)}\nLH:{sum(map(bool, lines.values()))}\nend_of_record\n")


if __name__ == "__main__":
    with ExitStack() as stack:
        inputs = [stack.enter_context(open(path, encoding="utf-8")) for path in sys.argv[1:]]
        merge_lcov(inputs, sys.stdout)
