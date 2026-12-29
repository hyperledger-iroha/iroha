#!/usr/bin/env python3
"""Compare the funded transition sequence and complete statement in Rust, Python and Lean.

Live mode materializes the retained Core leaf and two synthetic fixtures.
Offline mode consumes the original typed inputs, source contexts, public fields
and retained transition TSVs. Slot, permission root and transaction set hash
are source inputs. Every effect boundary is recomputed from chronological leaves.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_journal_replay import DOMAIN, expected_journal, fields, le
from fastpq_manifest_replay import TOOLS, build_output
from fastpq_port_replay import marked
from fastpq_tape_replay import CASES, CRATES, QUANTITY_SCHEMA, decimal, expected_rows, fixed, frame


PUBLIC_SCHEMA = bytes.fromhex("c5239523b2c02ddd6cabc1229d236573")
ROW_SCHEMA = bytes.fromhex("4d61c5a95d54e4d48dc7fa963cc2c473")
SEQUENCE_SCHEMA = bytes.fromhex("9578a1a9cbbc096c96198b64cfc369f9")
STATEMENT_SCHEMA = bytes.fromhex("f745d773bb166a9fdfc27c973a942864")
TAGS = {"transfer": 32, "mint": 33, "burn": 34, "retire": 37}


def compile_probe(deps: Path, binary: Path, tools: Path = TOOLS) -> None:
    flags = ["-L", f"dependency={deps.resolve()}"]
    for name in CRATES:
        libs = list(deps.glob(f"lib{name}-*.rlib"))
        if len(libs) != 1:
            raise ValueError(f"expected one {name} library in {deps}")
        flags += ["--extern", f"{name}={libs[0].resolve()}"]
    build_output(["rustc", "--edition=2024", "-Dwarnings", *flags,
                  str(tools / "FastpqTransitionOracle.rs"), "-o", str(binary)])


def root(leaves: dict[int, bytes]) -> bytes:
    """Fold the occupied nodes of a height-32 tree with level-specific padding."""
    if not leaves:
        raise ValueError("expected a nonempty source effect tape")
    for level in range(32):
        pad = marked(b"fastpq:v1:smt:pad|" + le(level, 8))
        leaves = {
            parent: marked(b"fastpq:v1:smt:node|" + leaves.get(2*parent, pad)
                           + leaves.get(2*parent + 1, pad))
            for parent in {key >> 1 for key in leaves}
        }
    return leaves[0]


def roots(rows: list[list[str]]) -> list[bytes]:
    """Seed each path once, then recompute the full root after each pair of legs."""
    if len(rows) % 2:
        raise ValueError("incomplete effect pair")
    order = sorted(rows, key=lambda r: (int(r[0]), int(r[1])))
    leaves = {}
    for i, row in enumerate(order):
        if (int(row[0]), int(row[1])) != divmod(i, 2):
            raise ValueError("incorrect chronological port")
        leaves.setdefault(decimal(row[6], 32), fixed(row[10], 32))
    result = [root(leaves)]
    for row in order:
        path = int(row[6])
        if leaves[path] != fixed(row[10], 32):
            raise ValueError("inconsistent chronological pre-leaf")
        leaves[path] = fixed(row[11], 32)
        if row[1] == "1":
            result.append(root(leaves))
    return result


def public_body(public: bytes, source: bytes, boundaries: list[bytes]) -> bytes:
    if public.count(b"\n") != 1 or not public.endswith(b"\n") or b"\r" in public:
        raise ValueError("expected one public input row")
    space, slot, old, new, perm, txs = public[:-1].decode("ascii").split("\t")
    dsid, timestamp = fixed(space, 16), decimal(slot, 64)
    if dsid != le(decimal(source.decode("ascii").strip().split("\t")[-1], 64), 16):
        raise ValueError("data space differs from source entry")
    if timestamp != 5_000_000:
        raise ValueError("unexpected fixture slot")
    first, last = boundaries[0], boundaries[-1]
    if (first, last) != (fixed(old, 32), fixed(new, 32)):
        raise ValueError("public roots differ from touched leaves")
    return fields(dsid, le(timestamp, 8), first, last, fixed(perm, 32), fixed(txs, 32))


def units(scale: int, value: int) -> bytes:
    """Full normalized quantity frame, including all 19 limbs."""
    raw = le(value, 76)
    limbs = fields(*(raw[i:i+4] for i in range(0, len(raw), 4)))
    return frame(QUANTITY_SCHEMA, fields(le(scale), limbs))


def transition(op: str, row: list[str]) -> bytes:
    """A transition contains three byte vectors and the operation discriminant."""
    key = bytes.fromhex(row[4])
    scale = int(row[7])
    pre, post = (units(scale, int(x)) for x in row[8:10])
    return fields(le(len(key), 8) + key, le(len(pre), 8) + pre, le(len(post), 8) + post,
                  le(TAGS[op]))


def expected_transitions(case: str, data: bytes, source: bytes, public: bytes) -> bytes:
    """Reconstruct the statement from original facts and independently derived rows."""
    journal = expected_journal(case, data, source)
    tape = bytes.fromhex(journal.decode("ascii").splitlines()[-1].split("\t")[1])
    rows = [line.split("\t") for line in expected_rows(case, data).decode("ascii").splitlines()]
    boundaries = roots(rows)
    pub = public_body(public, source, boundaries)
    lines = [f"public\t{pub.hex()}\t{frame(PUBLIC_SCHEMA, pub).hex()}\n"]
    bodies = []
    for position, row in enumerate(rows):
        body = transition(CASES[case][int(row[0])], row)
        bodies.append(body)
        encoded = frame(ROW_SCHEMA, body)
        lines.append(f"transition\t{position}\t{body.hex()}\t{encoded.hex()}\n")
    sequence = le(len(rows), 8) + fields(*bodies)
    wire = frame(SEQUENCE_SCHEMA, sequence)
    ordering = marked(DOMAIN + b"ordering|" + wire)
    lines.append(f"sequence\t{sequence.hex()}\t{wire.hex()}\t{ordering.hex()}\n")
    lines.append("intermediate" + "".join(f"\t{h.hex()}" for h in boundaries[1:-1]) + "\n")
    statement = fields(pub, ordering, sequence, tape)
    wire = frame(STATEMENT_SCHEMA, statement)
    digest = marked(DOMAIN + b"statement|" + wire)
    lines.append(f"statement\t{statement.hex()}\t{wire.hex()}\t{digest.hex()}\n")
    return "".join(lines).encode("ascii")


def compare(*, deps: Path | None = None, frame_path: Path | None = None,
            digest: Path | None = None, fixtures: Path | None = None,
            output: Path | None = None, tools: Path = TOOLS) -> None:
    """Compare complete outputs before writing the twelve replay files."""
    saved = {}
    with tempfile.TemporaryDirectory(prefix="fastpq-transition-") as temp:
        binary = Path(temp) / "oracle"
        if fixtures is None:
            if deps is None or frame_path is None or digest is None:
                raise ValueError("live transition replay needs --deps, --frame and --digest")
            compile_probe(deps, binary, tools)
        for case in CASES:
            tape = Path(temp) / f"tape-{case}-input.tsv"
            ctx = Path(temp) / f"journal-{case}-context.tsv"
            pub = Path(temp) / f"transition-{case}-public.tsv"
            target = f"transition-{case}-rows.tsv"
            if fixtures is None:
                flags = [] if case == "core" else [f"--{case}"]
                rust = subprocess.check_output([binary, frame_path, digest, tape, ctx, pub, *flags])
            else:
                for path in (tape, ctx, pub):
                    path.write_bytes((fixtures / path.name).read_bytes())
                rust = (fixtures / target).read_bytes()
            data, source, public = tape.read_bytes(), ctx.read_bytes(), pub.read_bytes()
            if rust != expected_transitions(case, data, source, public):
                raise ValueError(f"{case} Rust transitions disagree with typed input and context")
            env = {**os.environ, "FASTPQ_TAPE_INPUT": str(tape), "FASTPQ_TAPE_CASE": case,
                   "FASTPQ_JOURNAL_CONTEXT": str(ctx), "FASTPQ_TRANSITION_PUBLIC": str(pub)}
            lean = subprocess.check_output(
                ["lean", "-j1", str(tools / "FastpqTransitionReplay.lean")],
                env=env, stdin=subprocess.DEVNULL)
            if lean != rust:
                offset = next((i for i, (a, b) in enumerate(zip(rust, lean)) if a != b),
                              min(len(rust), len(lean)))
                raise ValueError(f"{case} Rust and Lean differ at byte {offset}")
            saved[tape.name], saved[ctx.name] = data, source
            saved[pub.name], saved[target] = public, rust
    count = 2 * sum(map(len, CASES.values()))
    report = (f"Matched {count} transitions, three ordering hashes and three complete statements. "
              "Recomputed six endpoint roots and seven intermediate roots.")
    if output is not None:
        for name, data in saved.items():
            path = output / name
            if (name.startswith(("tape-", "journal-")) and path.exists()
                    and path.read_bytes() != data):
                raise ValueError(f"{name} differs from the existing replay")
        output.mkdir(parents=True, exist_ok=True)
        for name, data in saved.items():
            (output / name).write_bytes(data)
        (output / "transition-comparison.log").write_text(report + "\n", encoding="ascii")
    print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--deps", type=Path, help="directory of compiled Rust dependencies")
    mode.add_argument("--fixtures", type=Path, help="replay the twelve retained TSVs")
    parser.add_argument("--frame", type=Path, help="complete Core capture frame")
    parser.add_argument("--digest", type=Path, help="file containing its marked hash in hex")
    parser.add_argument("--output", type=Path, help="directory for checked fixtures and report")
    parser.add_argument("--tools", type=Path, default=TOOLS, help="path to the Lean tools")
    args = parser.parse_args()
    if args.deps and not (args.frame and args.digest):
        parser.error("--deps requires --frame and --digest")
    if args.fixtures and (args.frame or args.digest):
        parser.error("--fixtures excludes --frame and --digest")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled transition modules")
    compare(deps=args.deps, frame_path=args.frame, digest=args.digest, fixtures=args.fixtures,
            output=args.output, tools=args.tools)


if __name__ == "__main__":
    main()
