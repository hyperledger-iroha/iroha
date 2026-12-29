#!/usr/bin/env python3
"""Compare byte-derived payment costs and return states with the Rust readers.

The Lean input contains only limits and wire bytes. Use --trace-deps with
the isolated fastpq_child_trace.py build to compare the chronological debit
requests as well as the decisions and counters of the ordinary build.
"""
from __future__ import annotations

import argparse
import itertools
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_ledger_reveal import FIXTURE, libraries, wire
from fastpq_manifest_replay import TOOLS, build_output
from fastpq_payment_budget import Caps, vectors


def wrap(raw: bytes) -> bytes:
    n = len(raw)
    header = bytearray()
    while n >= 128:
        header.append(n % 128 + 128)
        n //= 128
    return bytes(header) + bytes([n]) + raw


def parts(raw: bytes, count: int) -> list[bytes]:
    """Split compact fields with canonical lengths and no trailing bytes."""
    result = []
    for _ in range(count):
        size = 0
        for i, b in enumerate(raw[:10]):
            size += (b & 127) << (7 * i)
            if b < 128:
                break
        else:
            raise ValueError("missing compact length")
        if size >= 1 << 64:
            raise ValueError("compact length overflow")
        body = raw[i + 1:i + 1 + size]
        if len(body) != size or wrap(body) != raw[:i + 1 + size]:
            raise ValueError("bad compact field")
        result.append(body)
        raw = raw[i + 1 + size:]
    if raw:
        raise ValueError("trailing bytes")
    return result


def metadata(entries: list[tuple[str, str]]) -> bytes:
    return len(entries).to_bytes(8, "little") + b"".join(
        wrap(wrap(wrap(k.encode())) + wrap(wrap(wrap(v.encode())))) for k, v in entries)


def bodies(signed: str) -> dict[str, bytes]:
    result = {}
    for line in signed.splitlines():
        name, tx, payload, _, _, _, _ = line.split("\t")
        if name + "T" in result:
            raise ValueError(f"duplicate sample {name}")
        raw = bytes.fromhex(tx)
        if raw[:1] != b"\x01" or parts(raw[1:], 4)[1] != bytes.fromhex(payload):
            raise ValueError(f"unexpected framing in {name}")
        xs = parts(bytes.fromhex(payload), 9)
        for kind, idx in [("I", 3), ("F", 6), ("M", 7)]:
            result[name + kind] = xs[idx]
        result[name + "T"] = raw[1:]
    for label, value in [
            ("scalar", "0"), ("str", '"hello"'), ("array", "[1,2]"),
            ("object", '{"a":0}'), ("deep", r'{"a":["東",{}],"b\n":"\u0000"}'),
            ("escape", r'{"a":["東",{}],"b\n":1}')]:
        result[label + "M"] = metadata([("note", value)])
    for n in (2, 5, 11, 12, 18):
        result[f"map{n}M"] = metadata([(f"note{i:02d}", str(i)) for i in range(n)])
    return result


# Regression points for these fixed signed samples, in Caps field order.
# Each is tested jointly, with each guard just below its boundary, and
# independently at partial budgets. No charge is supplied to the reader.
EDGES = {
    "fixtureI": Caps(215, 251, 316, 1535, 3),
    "fixtureF": Caps(0, 16, 0, 0, 3),
    "fixtureM": Caps(0, 8, 0, 0, 1),
    "fixtureT": Caps(215, 411, 462, 2714, 3),
    "zeroI": Caps(214, 250, 315, 1521, 3),
    "zeroF": Caps(0, 16, 0, 0, 3),
    "zeroM": Caps(0, 8, 0, 0, 1),
    "zeroT": Caps(214, 405, 461, 2688, 3),
    "narrowI": Caps(222, 258, 323, 1577, 3),
    "narrowF": Caps(0, 16, 0, 0, 3),
    "narrowM": Caps(0, 8, 0, 0, 1),
    "narrowT": Caps(222, 413, 469, 2760, 3),
    "signpadI": Caps(223, 259, 324, 1583, 3),
    "signpadF": Caps(0, 16, 0, 0, 3),
    "signpadM": Caps(0, 8, 0, 0, 1),
    "signpadT": Caps(223, 414, 470, 2768, 3),
    "minimalI": Caps(215, 251, 316, 1535, 3),
    "minimalF": Caps(0, 16, 0, 0, 3),
    "minimalM": Caps(0, 8, 0, 0, 1),
    "minimalT": Caps(215, 406, 462, 2704, 3),
    "replayI": Caps(216, 252, 317, 1541, 3),
    "replayF": Caps(0, 16, 0, 0, 3),
    "replayM": Caps(2, 54, 2, 671, 3),
    "replayT": Caps(216, 458, 465, 3485, 3),
    "feesI": Caps(216, 252, 317, 1541, 3),
    "feesF": Caps(2, 127, 2, 278, 6),
    "feesM": Caps(2, 54, 2, 671, 3),
    "feesT": Caps(216, 569, 467, 3985, 6),
    "scopedI": Caps(226, 262, 327, 1601, 5),
    "scopedF": Caps(2, 127, 2, 278, 6),
    "scopedM": Caps(2, 54, 2, 671, 3),
    "scopedT": Caps(226, 579, 477, 4065, 6),
    "wideI": Caps(233, 269, 334, 1651, 5),
    "wideF": Caps(0, 16, 0, 0, 3),
    "wideM": Caps(2, 88, 2, 773, 3),
    "wideT": Caps(233, 504, 482, 3789, 5),
    "scalarM": Caps(1, 19, 1, 455, 3),
    "strM": Caps(1, 25, 1, 478, 3),
    "arrayM": Caps(2, 23, 3, 469, 4),
    "objectM": Caps(1, 25, 2, 474, 4),
    "deepM": Caps(2, 49, 5, 555, 5),
    "escapeM": Caps(2, 42, 5, 533, 5),
    "map2M": Caps(2, 34, 2, 611, 3),
    "map5M": Caps(5, 73, 5, 1061, 3),
    "map11M": Caps(11, 152, 11, 1964, 3),
    "map12M": Caps(12, 166, 12, 3048, 3),
    "map18M": Caps(18, 250, 18, 4380, 3),
}


def probes(samples: dict[str, bytes]) -> str:
    if samples.keys() != EDGES.keys():
        raise ValueError("missing or unexpected payment samples")
    lines = []
    for name, data in samples.items():
        edge = EDGES[name]
        cases = {"trace": Caps()}
        if name == "fixtureT":
            cases.update(vectors())
        else:
            choices = [(x - 1, x) if x else (0,) for x in edge]
            cases.update((f"joint-{i}", Caps(*caps))
                         for i, caps in enumerate(itertools.product(*choices)))
            for axis, n in zip(Caps._fields, edge, strict=True):
                for cap in sorted({0, n // 4, n // 2, 3 * n // 4, max(n - 1, 0), n, n + 1}):
                    cases[f"{axis}-{cap}"] = Caps(**{axis: cap})
        raw = ",".join(map(str, data))
        for case, limits in cases.items():
            lines.append(f"{name}-{case} {name[-1]} {' '.join(map(str, limits))} {raw}\n")
            raw = "-"
    return "".join(lines)


def events(log: str) -> dict[str, list[str]]:
    """Keep all reservations, including zero requests. Require complete records."""
    result = {}
    active = None
    for line in log.splitlines():
        op, value = line.split()
        if op == "@begin" and active is None and value not in result:
            active = value
            result[active] = []
        elif op == "@end" and active == value:
            active = None
        elif active is not None and op in ("@E", "@B", "@F", "@S", "@D") and value.isdigit():
            if op in ("@E", "@B"):
                result[active].append(op[1] + value)
        else:
            raise ValueError(f"unexpected trace line {line}")
    if active is not None or not result:
        raise ValueError("incomplete Norito trace")
    return result


def validate(inputs: str, rust: str, lean: str, traced: dict[str, list[str]] | None) -> str:
    passed = requests = count = 0
    baseline = []
    for row, left, right in zip(inputs.splitlines(), rust.splitlines(),
                                lean.splitlines(), strict=True):
        name, kind, *fields, _ = row.split()
        sample, case = name.split("-", 1)
        if len(fields) != len(Caps._fields):
            raise ValueError(f"missing limits at {name}")
        caps = Caps(*map(int, fields))
        if any(n < 0 or n >= 1 << 64 for n in caps):
            raise ValueError(f"limit out of range at {name}")
        edge = EDGES[sample]
        got, ok, el, by = left.split()
        label, decision, used, paid, *schedule = right.split()
        if left != " ".join([label, decision, used, paid]):
            raise ValueError(f"reader mismatch at {name}\nRust {left}\nLean {right}")
        fits = all(x >= y for x, y in zip(caps, edge, strict=True))
        if got != name or kind != sample[-1] or ok != str(int(fits)):
            raise ValueError(f"unexpected reader decision at {name}")
        if not (0 <= int(el) <= caps.elements and 0 <= int(by) <= caps.allocated):
            raise ValueError(f"impossible counters at {name}")
        if fits and (int(el), int(by)) != (edge.elements, edge.allocated):
            raise ValueError(f"unexpected debit at {name}")
        if case == "trace":
            baseline.append(name)
            if not fits or not schedule or traced is not None and schedule != traced.get(name):
                raise ValueError(f"debit order mismatch at {name}")
            requests += len(schedule)
        elif schedule:
            raise ValueError(f"unexpected schedule at {name}")
        count += 1
        passed += fits
    if not baseline or traced is not None and list(traced) != baseline:
        raise ValueError("unmatched trace records")
    report = f"Matched {count} reader returns, {passed} accepted and {count - passed} refused."
    if traced is not None:
        report += f" Matched {requests} ordered debits across {len(baseline)} traces."
    return report


def compile_reader(deps: Path, src: str, binary: Path) -> None:
    flags = libraries(deps)
    models = list(deps.glob("libiroha_model_base-*.rlib"))
    if len(models) != 1:
        raise ValueError(f"expected one iroha_model_base library in {deps}")
    build_output(["rustc", "--edition=2024", *flags, "--extern",
                  f"iroha_model_base={models[0].resolve()}", str(TOOLS / src), "-o", str(binary)])


def compare(deps: Path, traced_deps: Path | None, out: Path | None) -> None:
    with tempfile.TemporaryDirectory(prefix="fastpq-children-") as tmp:
        folder = Path(tmp)
        (folder / "tx.bin").write_bytes(wire(FIXTURE.read_text()))
        compile_reader(deps, "FastpqPayloadOracle.rs", folder / "oracle")
        signed = subprocess.check_output([folder / "oracle", folder / "tx.bin", "--limbs"], text=True)
        inputs = probes(bodies(signed))
        (folder / "child-input.txt").write_text(inputs, encoding="ascii")
        compile_reader(deps, "FastpqChildCosts.rs", folder / "plain")
        rust = subprocess.check_output([folder / "plain"], input=inputs,
                                       stderr=subprocess.DEVNULL, text=True)
        trace = None
        logs = {}
        if traced_deps:
            compile_reader(traced_deps, "FastpqChildCosts.rs", folder / "traced")
            base = "".join(line for line in inputs.splitlines(True) if "-trace " in line)
            result = subprocess.run([folder / "traced"], input=base, text=True,
                                    capture_output=True, check=True)
            if result.stdout != "".join(line for line in rust.splitlines(True) if "-trace " in line):
                raise ValueError("traced Rust and ordinary Rust disagree")
            trace = events(result.stderr)
            logs["child-events.txt"] = result.stderr
        lean = subprocess.check_output(
            ["lean", "-j1", str(TOOLS / "FastpqChildCostsReplay.lean")],
            env={**os.environ, "FASTPQ_CHILD_COSTS": tmp}, text=True)
        report = validate(inputs, rust, lean, trace)
        if out:
            out.mkdir(parents=True, exist_ok=True)
            logs.update({"child-input.txt": inputs, "child-whole.txt": rust, "child-lean.txt": lean,
                         "child-signed.tsv": signed, "child-comparison.log": report + "\n"})
            for name, data in logs.items():
                (out / name).write_text(data, encoding="ascii")
        print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=os.environ.get("FASTPQ_REVEAL_DEPS"))
    parser.add_argument("--trace-deps", type=Path, default=os.environ.get("FASTPQ_TRACE_DEPS"))
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if not args.deps or not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH and pass --deps or set FASTPQ_REVEAL_DEPS")
    compare(args.deps, args.trace_deps, args.output)


if __name__ == "__main__":
    main()
