#!/usr/bin/env python3
"""Compare compact AccountId and Single authority witnesses with Lean.

The T row additionally decodes and verifies the full versioned payment in
Rust, then compares the bound account and key with Lean's wire projection.
The child rows (A and W) exercise only decoding under one shared owner.
They compare exact-length results and cumulative element and byte counters.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
from typing import NamedTuple

from fastpq_ledger_reveal import FIXTURE, libraries, wire
from fastpq_manifest_replay import TOOLS, build_output
from fastpq_signature_cursor import compact, wrap


class Limits(NamedTuple):
    sequence: int = 1024
    field: int = 1024
    elements: int = 1024
    allocated: int = 2048
    depth: int = 8


class Case(NamedTuple):
    reader: str
    raw: bytes
    limits: Limits = Limits()


def counted(body: bytes) -> bytes:
    return len(body).to_bytes(8, "little") + body


def single(key: bytes, algorithm: int = 0) -> bytes:
    return bytes(4) + wrap(algorithm.to_bytes(4, "little")) + wrap(counted(key))


def vectors(transaction: bytes) -> dict[str, Case]:
    """Use the committed payment's two real fields as the mutation seeds."""
    account, witness = transaction[182:240], transaction[557:]
    if (len(transaction) != 607 or transaction[0] != 1 or transaction[181] != 58 or
            transaction[556] != 50 or account != counted(account[8:]) or
            account[8:10] != b"\x04\x01" or witness != single(witness[-32:])):
        raise ValueError("unexpected authority fields in payment fixture")
    key = witness[-32:]
    rows = {"payment": Case("T", transaction)}
    for kind, data, size, cost in (("A", account, 50, 50), ("W", witness, 32, 64)):
        rows[f"{kind}-transfer"] = Case(kind, data)
        for n in range(len(data)):
            rows[f"{kind}-cut-{n}"] = Case(kind, data[:n])
        for i, suffix in enumerate((b"\x00", b"\xff", data)):
            rows[f"{kind}-tail-{i}"] = Case(kind, data + suffix)
        for name, edge in (("sequence", size), ("field", 40), ("elements", size),
                           ("allocated", cost), ("depth", 1)):
            for n in range(edge + 2):
                limits = Limits()._replace(**{name: n})
                rows[f"{kind}-{name}-{n}"] = Case(kind, data, limits)
        for n in (0, 1, 7, 8, 31, 32, 33, 49, 50, 51, 127, 128, 129, 255, 256,
                  1023, 1024, 1025, 2**32, 2**63 - 1, 2**63, 2**64 - 1):
            at = 0 if kind == "A" else 10
            mutated = data[:at] + n.to_bytes(8, "little") + data[at+8:]
            rows[f"{kind}-count-{n}"] = Case(kind, mutated)
        for i, byte in enumerate(data):
            mutated = data[:i] + bytes([byte ^ 255]) + data[i+1:]
            rows[f"{kind}-flip-{i}"] = Case(kind, mutated)

    for header in range(256):
        curves = range(256) if header in (4, 12, 20) else (0, 1, 255)
        for curve in curves:
            raw = account[:8] + bytes([header, curve]) + account[10:]
            rows[f"A-header-{header}-{curve}"] = Case("A", raw)
    for n in (0, 1, 2, 7, 8, 31, 32, 33, 49, 50, 51, 119, 120, 127, 128, 255, 256):
        rows[f"A-size-{n}"] = Case("A", counted((account[8:] + bytes(n))[:n]))
        rows[f"W-size-{n}"] = Case("W", single((key + bytes(n))[:n]))
    for n in (*range(15), 255, 2**32 - 1):
        rows[f"W-alg-{n}"] = Case("W", single(key, n))
    for pos in (4, 9):
        for n in (*range(52), 127, 128, 255, 256, 2**63, 2**64 - 1, 2**64):
            raw = witness[:pos] + compact(n) + witness[pos+1:]
            rows[f"W-width-{pos}-{n}"] = Case("W", raw)
        for n in range(1, 12):
            prefix = bytes([witness[pos] | 128]) + b"\x80" * (n-1) + b"\x00"
            rows[f"W-nonminimal-{pos}-{n}"] = Case("W", witness[:pos] + prefix + witness[pos+1:])
    rows["W-zero-key"] = Case("W", single(bytes(32)))
    rows["W-key-extra"] = Case("W", witness[:9] + wrap(counted(key) + b"x"))
    rows["W-key-short"] = Case("W", witness[:9] + wrap(counted(key)[:-1]))
    return rows


def generate(deps: Path, folder: Path, cases: dict[str, Case]) -> str:
    """Compile the standalone oracle against the selected Rust libraries."""
    binary = folder / "authority"
    build_output(["rustc", "--edition=2024", *libraries(deps),
                  str(TOOLS / "FastpqAuthorityReplay.rs"), "-o", str(binary)])
    path = folder / "input"
    with path.open("w", encoding="ascii") as out:
        for label, case in cases.items():
            print(label, case.reader, *case.limits, *case.raw, file=out)
    with path.open("rb") as source:
        return subprocess.check_output([binary], stdin=source, text=True)


def validate(cases: dict[str, Case], output: str) -> None:
    """Reject missing rows, mismatched labels, impossible charges and wrong bytes."""
    lines = output.splitlines()
    if not cases or len(lines) != len(cases):
        raise ValueError("incomplete authority replay")
    for (label, (kind, raw, limits)), line in zip(cases.items(), lines, strict=True):
        fields = line.split()
        if len(fields) != 5 or fields[:2] != [label, kind]:
            raise ValueError(f"wrong authority row for {label}")
        elements, paid, value = fields[2:]
        decoded = None if value == "-" else bytes(map(int, value.split(",")))
        if kind == "T":
            if (elements, paid) != ("-", "-") or decoded != raw[190:240] + raw[-32:]:
                raise ValueError(f"wrong bound authority for {label}")
            continue
        count, allocation = int(elements), int(paid)
        if not (0 <= count <= min(limits.sequence, limits.elements) and
                0 <= allocation <= limits.allocated):
            raise ValueError(f"invalid charge for {label}")
        if decoded is None:
            if label in ("A-transfer", "W-transfer"):
                raise ValueError(f"unexpected refusal for {label}")
            continue
        expected, totals = ((counted(decoded), (50, 50)) if kind == "A" else
                            (single(decoded), (32, 64)))
        if len(decoded) != totals[0] or expected != raw or (count, allocation) != totals:
            raise ValueError(f"wrong authority projection for {label}")


def compare(deps: Path, out: Path | None = None) -> None:
    cases = vectors(wire(FIXTURE.read_text()))
    with tempfile.TemporaryDirectory(prefix="fastpq-authority-") as tmp:
        folder = Path(tmp)
        rust = generate(deps, folder, cases)
        validate(cases, rust)
        lean = subprocess.check_output(
            ["lean", "-j1", "--run", str(TOOLS / "FastpqAuthorityReplay.lean"), str(folder / "input")],
            text=True,
        )
        validate(cases, lean)
        if rust != lean:
            for label, left, right in zip(cases, rust.splitlines(), lean.splitlines(), strict=True):
                if left != right:
                    raise ValueError(f"authority mismatch at {label}\nRust {left}\nLean {right}")
            raise ValueError("authority replay formatting differs")
        if out is not None:
            out.write_text(rust, encoding="ascii")
    print(f"Matched {len(cases)} authority cases ({len(set(cases.values()))} distinct), "
          "including the signed 607-byte payment.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=os.environ.get("FASTPQ_REVEAL_DEPS"))
    parser.add_argument("--output", type=Path, help="retain the matched Rust rows")
    args = parser.parse_args()
    if not args.deps:
        parser.error("pass --deps or set FASTPQ_REVEAL_DEPS")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled payment modules")
    compare(args.deps, args.output)


if __name__ == "__main__":
    main()
