#!/usr/bin/env python3
"""Compare funded Rust execution-effect rows with the two-port Lean model.

The Rust and Lean programs generate the same transfers independently. The Rust
oracle supplies its own source context, then uses the public materializer and
funded preparation APIs. Each side emits the complete key, quantity, three
marked hashes, base word, allocated path, key index and sorted row position
for both sides of each update.
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_manifest_replay import TOOLS, build_output


CRATES = ("iroha_data_model", "iroha_crypto", "iroha_allocation", "iroha_model_base", "fastpq_prover")
CASES = ((0, 0), (1, 0), (7, 8), (137, 17), (255, 28))
SCOPES = (None, 0, 7, 2**64 - 1)
PREFIX = b"iroha:fastpq:execution-quantity-key:v1\0"


def compile_probe(deps: Path, binary: Path) -> None:
    """Require exactly one compiled library for each direct dependency."""
    flags = ["-L", f"dependency={deps.resolve()}"]
    for name in CRATES:
        libs = list(deps.glob(f"lib{name}-*.rlib"))
        if len(libs) != 1:
            raise ValueError(f"expected one {name} library in {deps}")
        flags += ["--extern", f"{name}={libs[0].resolve()}"]
    build_output(["rustc", "--edition=2024", "-Dwarnings", *flags,
                  str(TOOLS / "FastpqPortOracle.rs"), "-o", str(binary)])


def marked(data: bytes) -> bytes:
    """Independently check the exact digest input and Iroha's marker."""
    raw = hashlib.blake2b(data, digest_size=32).digest()
    return raw[:-1] + bytes([raw[-1] | 1])


def read_units(frame: bytes) -> tuple[int, int]:
    """Check compact field lengths and recover all 608 bits of the common-scale units."""
    if (len(frame) != 141 or frame[:6] != b"NRT0\0\0" or frame[39:41] != b"\x02\x04"
            or frame[45] != 95 or frame[46::5] != b"\x04" * 19):
        raise ValueError("malformed compact quantity frame")
    magnitude = b"".join(frame[i:i+4] for i in range(47, 141, 5))
    return int.from_bytes(frame[41:45], "little"), int.from_bytes(magnitude, "little")


def expected(n: int, scale: int) -> tuple[int, int, int, int]:
    """Compute both balances before and after moving one unit."""
    unit = 10**scale
    source, recipient = (13, 12) if n == 0 else ((1, 0) if n == 1 else ((2**511 - 1) * unit, 1))
    return source, source - unit, recipient, recipient + unit


def validate(rust: str, lean: str) -> int:
    """Check label order, exact keys, integer quantities, digests and allocated paths."""
    rows = rust.splitlines()
    if len(rows) != len(CASES) * len(SCOPES) * 4:
        raise ValueError("incomplete transfer comparison")
    if rust != lean:
        other = lean.splitlines()
        row = next((i for i, (x, y) in enumerate(zip(rows, other)) if x != y),
                   min(len(rows), len(other)))
        raise ValueError(f"Rust and Lean differ at port row {row}")
    for index in range(0, len(rows), 4):
        case, pos = divmod(index // 4, len(SCOPES))
        n, scale = CASES[case]
        space = SCOPES[pos]
        values = expected(n, scale)
        path_table = {}
        positions = []
        for offset, row in enumerate(rows[index:index+4]):
            leg, phase = divmod(offset, 2)
            fields = row.split("\t")
            if len(fields) != 13 or fields[:4] != list(map(str, (n, pos, leg, phase))):
                raise ValueError(f"invalid port label at {index+offset}")
            raw, frame, key, value = map(bytes.fromhex, fields[4:8])
            base, path = map(int, fields[8:10])
            leaf = bytes.fromhex(fields[10])
            positions.append((raw, leg, int(fields[11]), int(fields[12])))
            suffix = (b"\x04" + bytes(4) if space is None else
                      b"\x0e\x01\0\0\0\x09\x08" + space.to_bytes(8, "little"))
            if (not raw.startswith(PREFIX + b"NRT0\0\0") or len(raw) != 212 + len(suffix)
                    or not raw.endswith(suffix) or raw[78:83] != b"\x02" + bytes(4)):
                raise ValueError(f"wrong balance key or scope at {index+offset}")
            if read_units(frame) != (scale, values[offset]):
                raise ValueError(f"wrong normalized quantity at {index+offset}")
            if (key != marked(b"fastpq:execution-effects:v1:key|" + raw)
                    or value != marked(b"fastpq:quantity:v1:smt:value|" + frame)
                    or leaf != marked(b"fastpq:v1:smt:leaf|" + key + value)):
                raise ValueError(f"wrong key, value or leaf hash at {index+offset}")
            if (base != int.from_bytes(key[:4], "little") or
                    path_table.setdefault(raw, (base, path)) != (base, path)):
                raise ValueError(f"inconsistent path at {index+offset}")
        if len(path_table) != (1 if n == 0 else 2):
            raise ValueError(f"incorrect self-transfer key reuse at {index}")
        key_order = sorted(path_table)
        row_order = sorted({(raw, leg) for raw, leg, _, _ in positions})
        for raw, leg, rank, slot in positions:
            if rank != key_order.index(raw) or slot != row_order.index((raw, leg)):
                raise ValueError(f"wrong key index or row position at {index}, leg {leg}")
        occupied = set()
        for raw in sorted(path_table):
            base, path = path_table[raw]
            if path != ((base + (base in occupied)) % 2**32):
                raise ValueError(f"wrong first-free path at {index}")
            occupied.add(path)
    return len(rows)


def compare(deps: Path, out: Path | None = None) -> None:
    with tempfile.TemporaryDirectory(prefix="fastpq-port-") as tmp:
        binary = Path(tmp) / "port"
        compile_probe(deps, binary)
        rust = subprocess.check_output([binary], text=True)
        lean = subprocess.check_output(
            ["lean", "-j1", "--run", str(TOOLS / "FastpqPortReplay.lean")],
            stdin=subprocess.DEVNULL, text=True)
    count = validate(rust, lean)
    report = (f"Matched {count} leaf values across {count // 4} funded transfers, including "
              "global and scoped keys, 19-limb quantities, marked digests, allocated paths, key indices and sorted positions.")
    if out is not None:
        out.mkdir(parents=True, exist_ok=True)
        for name, data in (("port-rust.txt", rust), ("port-lean.txt", lean),
                           ("port-comparison.log", report + "\n")):
            (out / name).write_text(data, encoding="ascii")
    print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=os.environ.get("FASTPQ_PORT_DEPS"))
    parser.add_argument("--output", type=Path, help="directory for paired rows and report")
    args = parser.parse_args()
    if not args.deps:
        parser.error("pass --deps or set FASTPQ_PORT_DEPS")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled funded statement modules")
    compare(args.deps, args.output)


if __name__ == "__main__":
    main()
