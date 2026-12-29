#!/usr/bin/env python3
"""Compare full compact payment decoder counters with Lean on the 607-byte fixture.

The child process probes the instruction, fee and metadata codecs separately
on fresh owners. It allocates each the residual budget after the preceding
framed lengths, signature and account counts, and earlier child deltas.
Lean checks each reached child's body and remaining limits. Unreached probes
have no effect. A second Rust invocation decodes the complete record only
after Lean has returned. Comparisons include partial debits on refusal.
"""
from __future__ import annotations

import argparse
import itertools
import os
from pathlib import Path
import subprocess
import tempfile
from typing import NamedTuple

from fastpq_ledger_reveal import FIXTURE, libraries, wire
from fastpq_manifest_replay import TOOLS, build_output


class Caps(NamedTuple):
    sequence: int = 1 << 20
    field: int = 1 << 20
    elements: int = 1 << 20
    allocated: int = 1 << 20
    depth: int = 256


# Independent regression expectations for this single fixed record.
EDGE = Caps(215, 411, 462, 2714, 3)


def vectors() -> dict[str, Caps]:
    """Keep the original 18 probes, sweep each axis, then combine the five edges."""
    rows = {"wide": Caps(), "exact": Caps(elements=EDGE.elements, allocated=EDGE.allocated)}
    for name, edge in zip(Caps._fields, (64, 411, 462, 2714)):
        for value in (0, edge - 1, edge, edge + 1):
            rows[f"{name}-{value}"] = Caps(**{name: value})
    for name, high in zip(Caps._fields, (216, 412, 463, 2715, 8), strict=True):
        for value in range(high + 1):
            rows[f"{name}-{value}"] = Caps(**{name: value})
    for i, caps in enumerate(itertools.product(*((x - 1, x) for x in EDGE))):
        rows[f"joint-{i}"] = Caps(*caps)
    return rows


def validate_probes(cases: dict[str, Caps], text: str) -> None:
    """Require exactly three child observations and no whole-record answer."""
    for (label, caps), line in zip(cases.items(), text.splitlines(), strict=True):
        name, *fields = line.split()
        values = list(map(int, fields))
        if name != label or len(values) != 20 or values[:5] != list(caps):
            raise ValueError(f"wrong probe header for {label}")
        for i in (5, 10, 15):
            e, b, ok, used, paid = values[i:i+5]
            if not (ok in (0, 1) and 0 <= used <= e <= caps.elements and
                    0 <= paid <= b <= caps.allocated):
                raise ValueError(f"invalid compound observation at {label}")
        if label == "wide" and [values[i:i+3] for i in (7, 12, 17)] != [
                [1, 316, 1535], [1, 0, 0], [1, 0, 0]]:
            raise ValueError("unexpected compound costs on the 607-byte fixture")


def validate(cases: dict[str, Caps], rust: str, lean: str) -> int:
    """Compare accept/refuse and the two cumulative counters at every return."""
    accepted = 0
    for (label, caps), left, right in zip(
            cases.items(), rust.splitlines(), lean.splitlines(), strict=True):
        if left != right:
            raise ValueError(f"payment budget mismatch at {label}\nRust {left}\nLean {right}")
        name, ok, elements, paid = left.split()
        passed = all(x >= y for x, y in zip(caps, EDGE, strict=True))
        if name != label or ok != str(int(passed)):
            raise ValueError(f"unexpected payment decision at {label}")
        counters = int(elements), int(paid)
        if not (0 <= counters[0] <= caps.elements and 0 <= counters[1] <= caps.allocated):
            raise ValueError(f"counter out of bounds at {label}")
        if passed and counters != (EDGE.elements, EDGE.allocated):
            raise ValueError(f"unexpected payment charges at {label}")
        accepted += passed
    return accepted


def compile_probe(deps: Path, binary: Path) -> None:
    flags = libraries(deps)
    models = list(deps.glob("libiroha_model_base-*.rlib"))
    if len(models) != 1:
        raise ValueError(f"expected one iroha_model_base library in {deps}")
    build_output(["rustc", "--edition=2024", *flags,
                  "--extern", f"iroha_model_base={models[0].resolve()}",
                  str(TOOLS / "FastpqPaymentBudget.rs"), "-o", str(binary)])


def compare(deps: Path, out: Path | None = None) -> None:
    cases = vectors()
    with tempfile.TemporaryDirectory(prefix="fastpq-budget-") as tmp:
        folder = Path(tmp)
        binary = folder / "probe"
        compile_probe(deps, binary)
        tx = wire(FIXTURE.read_text())
        caps = "".join(f"{k} {' '.join(map(str, v))}\n" for k, v in cases.items())
        (folder / "tx.bin").write_bytes(tx)
        (folder / "caps.txt").write_text(caps, encoding="ascii")
        probes = subprocess.check_output([binary, "children", folder], text=True)
        validate_probes(cases, probes)
        (folder / "budget.txt").write_text(probes, encoding="ascii")
        lean = subprocess.check_output(
            ["lean", "-j1", str(TOOLS / "FastpqPaymentBudget.lean")],
            env={**os.environ, "FASTPQ_PAYMENT_BUDGET": tmp}, text=True)
        rust = subprocess.check_output([binary, "whole", folder], text=True)
        accepted = validate(cases, rust, lean)
        report = (f"Matched {len(cases)} compact payment budgets, {accepted} accepted and "
                  f"{len(cases) - accepted} refused. The 607-byte fixture used "
                  f"{EDGE.elements} elements and {EDGE.allocated} bytes.")
        if out is not None:
            out.mkdir(parents=True, exist_ok=True)
            (out / "tx.bin").write_bytes(tx)
            for name, data in (("caps.txt", caps), ("budget.txt", probes), ("whole.txt", rust),
                               ("lean.txt", lean), ("comparison.log", report + "\n")):
                (out / name).write_text(data, encoding="ascii")
        print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=os.environ.get("FASTPQ_REVEAL_DEPS"))
    parser.add_argument("--output", type=Path, help="directory for tx.bin, probes and matched rows")
    args = parser.parse_args()
    if not args.deps:
        parser.error("pass --deps or set FASTPQ_REVEAL_DEPS")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled payment modules")
    compare(args.deps, args.output)


if __name__ == "__main__":
    main()
