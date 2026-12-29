#!/usr/bin/env python3
"""Compare the funded execution-effect path allocator with Lean on ordered balance keys.

Rows give a logical work limit and one or more ordered u32 bases. A dash means
that both ports have the same canonical key. Equal bases without a dash are
distinct keys with equal starting positions. The probe uses synthetic bases
directly and makes no assumptions about hash outputs.
For three or more keys, a refusal records the counter before the failed
allocation and the counter after the failing lookup, then the paths already
assigned. Successful traces retain the final charge and every assigned path.
The tree replay includes the children and height of each interval after
every attempted assignment. Both the recursive tree and indexed slots
must reproduce the Rust traversal. The slot replay exercises detached nodes.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import NamedTuple

from fastpq_inline_span import item
from fastpq_manifest_replay import ROOT, TOOLS, build_output

PUBLIC = ROOT / "crates/fastpq_prover/src/gadgets/public_transfer_statement.rs"
PATHS = PUBLIC.with_suffix("") / "execution_effect/funded_paths.rs"
ALLOCATION = ROOT / "crates/iroha_allocation/src"
TEMPLATE = TOOLS / "FastpqFundedPaths.rs"
U32_MAX = (1 << 32) - 1


def allocation_source() -> str:
    """Inline the std-only crate for standalone reproduction without an rlib."""
    body = (ALLOCATION / "lib.rs").read_text(encoding="utf-8")
    # Only production modules are compiled. Keep cfg(test) declarations intact.
    for module, path in (
        ("release", "release.rs"), ("shared", "shared.rs"),
        ("allocator_refusal", "allocation/allocator_refusal.rs"),
        ("buffer", "allocation/buffer.rs"), ("charged_shared", "allocation/shared.rs"),
        ("refund_batch", "allocation/refund_batch.rs"),
        ("retained_payload", "allocation/retained_payload.rs"),
    ):
        tag = f'#[path = "{path}"]\n' if "/" in path else "pub "
        declaration = f"{tag}mod {module};\n"
        if body.count(declaration) != 1:
            raise ValueError(f"missing or ambiguous declaration for {module}")
        visibility = "" if "/" in path else "pub "
        source = (ALLOCATION / path).read_text(encoding="utf-8")
        body = body.replace(declaration, f"{visibility}mod {module} {{\n{source}\n}}\n")
    return body + "\nextern crate self as iroha_allocation;\n"


def render(standalone: bool) -> str:
    """Inject the complete original FundedPaths module and the original arena audit."""
    helpers = PUBLIC.read_text(encoding="utf-8")
    tests = (PATHS.with_suffix("") / "tests.rs").read_text(encoding="utf-8")
    parts = {
        "allocation": allocation_source() if standalone else "",
        "funded_paths": PATHS.read_text(encoding="utf-8"),
        "audit": item(tests, "fn audit("),
        **{name: item(helpers, f"fn {name}(")
           for name in ("invariant", "checked_add", "check_limit")},
    }
    template = TEMPLATE.read_text(encoding="utf-8")
    marker = r"(?m)^ *// @extract (\w+)\n"
    if sorted(re.findall(marker, template)) != sorted(parts):
        raise ValueError("missing or ambiguous funded path template markers")
    return re.sub(marker, lambda match: parts[match[1]] + "\n", template)


def compile_probe(folder: Path) -> tuple[Path, Path]:
    """Build both the original allocation crate and the single-file archive probe."""
    folder = folder.resolve()
    command = ["rustc", "--edition=2024", "-Dwarnings"]
    lib = folder / "libiroha_allocation.rlib"
    build_output(command + ["--crate-type=rlib", "--crate-name=iroha_allocation",
                            str(ALLOCATION / "lib.rs"), "-o", str(lib)])
    linked = folder / "linked"
    archived = folder / "funded"
    for binary in (linked, archived):
        source = binary.with_suffix(".rs")
        source.write_text(render(binary == archived), encoding="utf-8")
        flags = ["--extern", f"iroha_allocation={lib}"] if binary == linked else []
        build_output(command + flags + [str(source), "-o", str(binary)])
    return linked, archived


class Case(NamedTuple):
    """An ordered list of one or two unique balance keys after deduplication."""
    limit: int
    first: int
    second: int | None


def vectors() -> list[Case]:
    """Exercise the charge boundaries, both adjacency directions and wrapping."""
    bases = (0, 1, 2, 65535, 65536, 0x11223344, 0x44332211,
             0x7fffffff, 0x80000000, 0x80000001, U32_MAX - 2, U32_MAX - 1, U32_MAX)
    return [Case(limit, a, b) for limit in (*range(9), U32_MAX)
            for a in bases for b in (None, *bases)]


def encode(rows: list[Case]) -> str:
    return "".join(f"{limit} {a} {b if b is not None else '-'}\n" for limit, a, b in rows)


def validate(rows: list[Case], linked: str, archived: str, lean: str) -> str:
    """Check every observation against the other two and the first-free specification."""
    if not rows:
        raise ValueError("empty funded path replay")
    passed = singles = repeated = wraps = 0
    for row, rust, copy, model in zip(rows, linked.splitlines(), archived.splitlines(),
                                     lean.splitlines(), strict=True):
        limit, a, b = row
        if b is None:
            singles += 1
            cost, result = 3, f"some {a}"
        else:
            repeated += int(a == b)
            wraps += int(a == b == U32_MAX)
            candidate = b if a != b else (b + 1) & U32_MAX
            cost, result = 6 + int(a == b == U32_MAX), f"some {a} {candidate}"
        expected = result if limit >= cost else "none"
        if not rust == copy == model == expected:
            raise ValueError(f"path mismatch on {row}: Rust {rust!r}, archive {copy!r}, "
                             f"Lean {model!r}, expected {expected!r}")
        passed += int(limit >= cost)
    return (f"Matched {len(rows)} funded path decisions, {passed} accepted, "
            f"{len(rows) - passed} refused. Inputs included {singles} single keys and "
            f"{repeated} equal-base pairs, including {wraps} at u32::MAX.")


class Trace(NamedTuple):
    """A longer sequence of distinct keys with synthetic starting positions."""
    limit: int
    bases: tuple[int, ...]


def traces() -> list[Trace]:
    """Include both rotation directions, double rotations, bridging and cyclic runs."""
    m = U32_MAX
    orders = (
        (2, 6, 10), (10, 6, 2), (10, 2, 6), (2, 10, 6),
        (0, 2, 4, 6, 1, 5, 3), (6, 4, 2, 0, 3, 1, 5),
        (8, 4, 12, 2, 6, 10, 14, 9, 7, 11, 5, 3),
        (m, m, m, m, m), (m - 2, m, 0, 2, m - 1, m - 2, m, 3),
        (0, 2, m - 1, m, 1, m - 1, m, 0, 1),
        (m, 0, m - 2, 2, m - 2, m, 0, m),
        (42,) * 10, (m - 4,) * 12, (0, m, 1, m - 1, 2, m - 2, 3, m - 3),
        (0x80000000, 0, m, 0x7fffffff, 0x80000000, 1, 0, m),
    )
    return [Trace(limit, bases) for bases in orders for limit in range(4 * len(bases) + 1)]


def encode_traces(rows: list[Trace]) -> str:
    return "".join(" ".join(map(str, (limit, *bases))) + "\n" for limit, bases in rows)


def expected_trace(row: Trace) -> str:
    """Linear first-free check, independent of the two interval representations."""
    paths = []
    steps = 0
    for base in row.bases:
        path = base
        while path in paths:
            path = (path + 1) & U32_MAX
        charge = 3 + int(path < base)
        if steps + charge > row.limit:
            # Each lookup increments the shared counter before checking its cap.
            return " ".join(map(str, ("stop", steps, row.limit + 1, *paths)))
        paths.append(path)
        steps += charge
    return " ".join(map(str, ("ok", steps, *paths)))


def validate_traces(rows: list[Trace], linked: str, archived: str, lean: str) -> str:
    """Check committed paths and charges, including the counter after refusal."""
    if not rows:
        raise ValueError("empty interval replay")
    passed = 0
    for row, rust, copy, model in zip(rows, linked.splitlines(), archived.splitlines(),
                                      lean.splitlines(), strict=True):
        expected = expected_trace(row)
        if not rust == copy == model == expected:
            raise ValueError(f"interval mismatch on {row}: {rust!r}, {copy!r}, "
                             f"{model!r}, expected {expected!r}")
        passed += int(expected.startswith("ok "))
    return (f"Matched {len(rows)} longer traces with {len({r.bases for r in rows})} orders, "
            f"{passed} accepted and {len(rows) - passed} refused. "
            "Compared every completed prefix and both counters on refusal.")


def validate_tree(inputs: str, linked: str, archived: str, lean: str) -> str:
    """Check every attempt against a linear search and both compiled tree snapshots."""
    if not linked or linked != archived or linked != lean:
        raise ValueError("tree replay differs between Rust and Lean")
    observations = iter(linked.splitlines())
    accepted = refused = 0
    for row, line in enumerate(inputs.splitlines()):
        limit, *bases = [int(s) for s in line.split() if s != "-"]
        occupied = set()
        image = "-"
        steps = 0
        for ordinal, base in enumerate(bases):
            path = base
            while path in occupied:
                path = (path + 1) & U32_MAX
            steps += 3 + (path < base)
            record = next(observations, "").split()
            if len(record) != 5 or record[:2] != [str(row), str(ordinal)]:
                raise ValueError(f"missing tree observation at {row}/{ordinal}")
            if steps > limit:
                if record[2:] != [str(limit + 1), "-", image]:
                    raise ValueError(f"refusal changed the tree or counter at {row}/{ordinal}")
                refused += 1
                break
            if record[2:4] != [str(steps), str(path)]:
                raise ValueError(f"wrong tree assignment at {row}/{ordinal}")
            image = record[4]
            occupied.add(path)
            accepted += 1
    if next(observations, None) is not None:
        raise ValueError("unexpected extra tree observation")
    return f"Matched {accepted} assignments and {refused} refusals with full preorder edges and heights."


def validate_slots(linked: str, archived: str, lean: str) -> str:
    """Reconstruct the physical slot array after every acquisition and release."""
    if not linked or linked != archived or linked != lean:
        raise ValueError("slot replay differs between Rust and Lean")
    sentinel = (1 << 64) - 1
    observations = iter(linked.splitlines())
    appended = released = reused = 0
    for seed in range(256):
        cells = []
        live = []
        free = sentinel
        for step in range(8):
            if live and seed & (1 << step):
                index = live.pop()
                cells[index] = (0, 0, free, sentinel, 0)
                free = index
                released += 1
            else:
                cell = (step, step + 11, sentinel, sentinel, 1)
                if free == sentinel:
                    live.append(len(cells))
                    cells.append(cell)
                    appended += 1
                else:
                    live.append(free)
                    index = free
                    free = cells[index][2]
                    cells[index] = cell
                    reused += 1
            current = [seed, step, free]
            for low, high, left, right, height in cells:
                current.extend([low, high, left, right, height])
                for value, width in ((left, 8), (right, 8), (low, 4), (high, 4), (height, 1)):
                    current.extend(value.to_bytes(width, "little"))
            current.append(len(live))
            if next(observations, None) != " ".join(map(str, current)):
                raise ValueError(f"slot mismatch at seed {seed}, step {step}")
    if next(observations, None) is not None:
        raise ValueError("unexpected extra slot observation")
    return f"Matched {appended} appends, {released} releases and {reused} reuses in detached storage."


def compare(out: Path | None = None) -> None:
    rows = vectors()
    longer = traces()
    short = encode(rows)
    inputs = short + encode_traces(longer)
    with tempfile.TemporaryDirectory(prefix="fastpq-funded-") as tmp:
        folder = Path(tmp)
        binaries = compile_probe(folder)
        rust, archived = (subprocess.check_output([binary], input=inputs, text=True)
                          for binary in binaries)
        observed = subprocess.run(
            ["lean", "-j1", "--run", str(TOOLS / "FastpqFundedReplay.lean")],
            input=short, stdout=subprocess.PIPE, text=True, check=False)
        if observed.returncode:
            # Lean writes elaboration errors to stdout alongside runtime output.
            raise RuntimeError(f"Lean replay exited {observed.returncode}: {observed.stdout[-2048:]}")
        data = folder / "all-rows.txt"
        data.write_text(inputs, encoding="ascii")
        interval = subprocess.run(
            ["lean", "-j1", str(TOOLS / "FastpqIntervalReplay.lean")],
            env={**os.environ, "FASTPQ_INTERVAL_ROWS": str(data)},
            stdout=subprocess.PIPE, text=True, check=False)
        if interval.returncode:
            raise RuntimeError(f"interval replay failed: {interval.stdout[-2048:]}")
        lean = interval.stdout
        if not lean.startswith(observed.stdout) or len(observed.stdout.splitlines()) != len(rows):
            raise ValueError("interval replay disagrees with the one- and two-key arena")
        streams = [stream.splitlines(keepends=True) for stream in (rust, archived, lean)]
        report = validate(rows, *("".join(stream[:len(rows)]) for stream in streams))
        report += "\n" + validate_traces(
            longer, *("".join(stream[len(rows):]) for stream in streams))
        for mode, tool in (("tree", "Tree"), ("slots", "Slot")):
            linked, standalone = (
                subprocess.check_output([binary, f"--{mode}"],
                                        input=inputs if mode == "tree" else "", text=True)
                for binary in binaries
            )
            result = subprocess.run(
                ["lean", "-j1", str(TOOLS / f"Fastpq{tool}Replay.lean")],
                env={**os.environ, "FASTPQ_TREE_ROWS": str(data)},
                stdout=subprocess.PIPE, text=True, check=False)
            if result.returncode:
                raise RuntimeError(f"{mode} replay failed: {result.stdout[-2048:]}")
            summary = (validate_tree(inputs, linked, standalone, result.stdout) if mode == "tree"
                       else validate_slots(linked, standalone, result.stdout))
            if mode == "tree":
                indexed = subprocess.run(
                    ["lean", "-j1", str(TOOLS / "FastpqIndexedReplay.lean")],
                    env={**os.environ, "FASTPQ_TREE_ROWS": str(data)},
                    stdout=subprocess.PIPE, text=True, check=False)
                if indexed.returncode or indexed.stdout != linked:
                    raise ValueError(f"indexed tree replay failed: {indexed.stdout[-512:]}")
                if out is not None:
                    out.mkdir(parents=True, exist_ok=True)
                    (out / "funded-indexed-lean.txt").write_text(indexed.stdout, encoding="ascii")
                summary += " The indexed arena reproduced each snapshot."
            report += "\n" + summary
            if out is not None:
                out.mkdir(parents=True, exist_ok=True)
                (out / f"funded-{mode}-rust.txt").write_text(linked, encoding="ascii")
                (out / f"funded-{mode}-lean.txt").write_text(result.stdout, encoding="ascii")
        if out is not None:
            out.mkdir(parents=True, exist_ok=True)
            (out / "funded.rs").write_bytes((folder / "funded.rs").read_bytes())
            for label, data in (("input.txt", inputs), ("rust.txt", rust),
                                ("lean.txt", lean), ("comparison.log", report + "\n")):
                (out / f"funded-{label}").write_text(data, encoding="ascii")
        print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="retain the standalone probe and observations")
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled FundedPair, FundedWalk and FundedExecution modules")
    compare(args.output)


if __name__ == "__main__":
    main()
