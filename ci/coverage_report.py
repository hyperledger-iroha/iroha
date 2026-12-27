"""Restore named functions to LLVM's branch and line LCOV export.

LLVM 23 handles branch-only records in getInstantiationGroups, but the
LCOV exporter still assumes every function has a first code region.
Use its JSON records for FN/FNDA and preserve all native branch counts.
"""

import sys


def write_lcov(trace, functions, output):
    """Stream both exports, retaining only named entries for included source files."""
    entries = {row[3:].rstrip("\n"): [] for row in trace if row.startswith("SF:")}
    if not entries:
        raise ValueError("empty LCOV input")
    for function in functions:
        filename = function["filenames"][0]
        if filename not in entries:
            continue
        regions = function["regions"]
        if not regions and function["branches"]:
            # A generated branch has no function start or entry counter.
            # Its BRDA records are already present in the native trace.
            continue
        entries[filename].append((regions[0][0], function["name"], function["count"]))

    trace.seek(0)
    filename, records = None, []
    for row in trace:
        if row.startswith(("FN:", "FNDA:")):
            raise ValueError("expected LCOV from llvm-cov -skip-functions")
        # LLVM counts unique definitions in FNF, while FN also lists instantiations.
        if row.startswith("FNF:") and int(row[4:]) > len(records):
            raise ValueError(f"missing function data for {filename}")
        output.write(row)
        if row.startswith("SF:"):
            filename = row[3:].rstrip("\n")
            records = entries.pop(filename)
            for start, name, _ in records:
                output.write(f"FN:{start},{name}\n")
            for _, name, count in records:
                output.write(f"FNDA:{count},{name}\n")


if __name__ == "__main__":
    import ijson

    with open(sys.argv[1], encoding="utf-8") as trace:
        write_lcov(trace, ijson.items(sys.stdin.buffer, "data.item.functions.item"), sys.stdout)
