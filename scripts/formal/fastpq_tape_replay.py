#!/usr/bin/env python3
"""Compare the Core capture and two synthetic tapes with FastpqTapeReplay.

Live mode verifies the retained frame in Rust and uses its original source
leaf. Offline mode replays the three saved TSV pairs without building Rust.
Neither mode treats the supplied frame digest as source authentication.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_manifest_replay import TOOLS, build_output
from fastpq_port_replay import CRATES as PORT_CRATES, PREFIX, marked


CRATES = (*PORT_CRATES, "norito")
OPS = ("transfer", "mint", "burn", "retire")
CASES = {"core": OPS[:3] + ("transfer",), "decimal": OPS[:3] + ("transfer",),
         "retire": ("burn", "retire")}
KEY_SCHEMA = bytes.fromhex("ca4147fbcab867c70e9a44d28733bb9f")
QUANTITY_SCHEMA = bytes.fromhex("b43e7901f1828f3dd3dd2d14203dc38f")


def compile_probe(deps: Path, binary: Path, tools: Path = TOOLS) -> None:
    """Use one coherent set of the six compiled public libraries."""
    flags = ["-L", f"dependency={deps.resolve()}"]
    for name in CRATES:
        libs = list(deps.glob(f"lib{name}-*.rlib"))
        if len(libs) != 1:
            raise ValueError(f"expected one {name} library in {deps}")
        flags += ["--extern", f"{name}={libs[0].resolve()}"]
    build_output(["rustc", "--edition=2024", "-Dwarnings", *flags,
                  str(tools / "FastpqTapeOracle.rs"), "-o", str(binary)])


def frame(schema: bytes, body: bytes) -> bytes:
    """Independent compact Norito fixture header with CRC-64/XZ over the body."""
    crc = 2**64 - 1
    for byte in body:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0xC96C5795D7870F42 if crc & 1 else 0)
    return (b"NRT0\0\0" + schema + b"\0" + len(body).to_bytes(8, "little")
            + (crc ^ (2**64 - 1)).to_bytes(8, "little") + b"\x02" + body)


def fixed(text: str, width: int) -> bytes:
    value = bytes.fromhex(text)
    if len(value) != width or text != value.hex():
        raise ValueError(f"expected {width} bytes in lowercase hex")
    return value


def decimal(text: str, bits: int) -> int:
    n = int(text)
    if not 0 <= n < 2**bits or text != str(n):
        raise ValueError(f"expected unsigned {bits}-bit decimal")
    return n


def port(columns: list[str], kind: str) -> bytes:
    """Rebuild just the three fixed V1 port forms from their typed components."""
    token, owner, definition, scope = columns
    raw = fixed(token, 32)
    if not raw[-1] & 1 or raw == bytes(31) + b"\x01":
        raise ValueError("invalid incarnation")
    asset = (b"\x20" + b"".join(bytes((1, b)) for b in fixed(definition, 16))
             + b"\x21\x20" + raw)
    if kind == "balance":
        suffix = (b"\x04" + bytes(4) if scope == "-" else
                  b"\x0e\x01\0\0\0\x09\x08" + decimal(scope, 64).to_bytes(8, "little"))
        balance = b"\x43" + asset + b"\x3a" + (50).to_bytes(8, "little") + fixed(owner, 50) + suffix
        body = bytes(4) + bytes((len(balance), 1)) + balance
    else:
        if owner != "-" or scope != kind:
            raise ValueError(f"invalid {kind} port")
        tag = 1 if kind == "supply" else 2
        body = tag.to_bytes(4, "little") + b"\x43" + asset
    return PREFIX + frame(KEY_SCHEMA, body)


def leaf(key_hash: bytes, scale: int, units: int) -> str:
    """Hash the full 19-limb normalized quantity, including high zero words."""
    raw = units.to_bytes(76, "little")
    body = b"\x04" + scale.to_bytes(4, "little") + b"\x5f"
    body += b"".join(b"\x04" + raw[i:i+4] for i in range(0, len(raw), 4))
    value = marked(b"fastpq:quantity:v1:smt:value|" + frame(QUANTITY_SCHEMA, body))
    return marked(b"fastpq:v1:smt:leaf|" + key_hash + value).hex()


def values(row: list[str], scale: int) -> tuple[int, int, int, int]:
    """Check original canonical quantities and the four chronological port values."""
    op = row[1]
    if op == "retire":
        if row[12:] != ["-"] * 10:
            raise ValueError("retirement carries no original quantities")
        return 0, 0, 1, 0
    units = []
    for i in range(12, 22, 2):
        n, s = decimal(row[i], 511), decimal(row[i+1], 5)
        if s > scale or (s and n % 10 == 0):
            raise ValueError("invalid original quantity scale")
        units.append(n * 10**(scale-s))
    amount, a, b, c, d = units
    changes = {"transfer": (-amount, amount), "mint": (amount, amount), "burn": (-amount, -amount)}
    if (b-a, d-c) != changes[op]:
        raise ValueError("inconsistent effect arithmetic")
    return a, b, c, d


def expected_rows(case: str, data: bytes) -> bytes:
    """Project this fixture's single asset, order distinct keys and resolve each path."""
    rows = [line.split("\t") for line in data.decode("ascii").splitlines()]
    if (len(rows) != len(CASES[case]) or not data.endswith(b"\n") or b"\r" in data
            or any(len(r) != 22 for r in rows)):
        raise ValueError(f"malformed {case} input")
    entries = []
    last = {}
    scale = max((decimal(s, 5) for row in rows if row[1] != "retire" for s in row[13::2]),
                default=0)
    if scale != {"core": 0, "decimal": 28, "retire": 3}[case]:
        raise ValueError(f"unexpected {case} scale")
    for ordinal, (row, op) in enumerate(zip(rows, CASES[case])):
        if row[:2] != [str(ordinal), op]:
            raise ValueError("incorrect ordinal or operation")
        for digest in row[2:4]:
            if not fixed(digest, 32)[-1] & 1:
                raise ValueError("unmarked authority or authorization digest")
        if case == "core":
            signer = fixed(rows[0][5], 50)
            authority = marked(b"iroha:fastpq:v1:authority|" + (50).to_bytes(8, "little") + signer)
            if authority.hex() != row[2]:
                raise ValueError("unexpected Core fixture authority")
        kinds = {"transfer": ("balance", "balance"), "retire": ("supply", "lifecycle")}
        amounts = values(row, scale)
        for leg, kind in enumerate(kinds.get(op, ("balance", "supply"))):
            cols = row[4+leg*4:8+leg*4]
            if cols[::2] != rows[0][4:8:2]:
                raise ValueError("fixture contains a different asset")
            if kind == "balance" and cols[3] != ("7" if case == "decimal" else "-"):
                raise ValueError("unexpected balance scope")
            key = port(cols, kind)
            before, after = amounts[2*leg:2*leg+2]
            if last.get(key, before) != before:
                raise ValueError("inconsistent repeated-key chronology")
            last[key] = after
            entries.append((key, OPS.index(op), ordinal, leg,
                            0 if kind == "lifecycle" else scale, before, after))
    if len(last) != 3:
        raise ValueError("expected three distinct keys")
    keys = {}
    occupied = set()
    for rank, key in enumerate(sorted(last)):
        digest = marked(b"fastpq:execution-effects:v1:key|" + key)
        base = path = int.from_bytes(digest[:4], "little")
        while path in occupied:
            path = (path+1) % 2**32
        occupied.add(path)
        keys[key] = (rank, digest, base, path)
    lines = []
    for pos, (key, _, ordinal, leg, s, before, after) in enumerate(sorted(entries)):
        rank, digest, base, path = keys[key]
        fields = (ordinal, leg, pos, rank, key.hex(), base, path, s, before, after,
                  leaf(digest, s, before), leaf(digest, s, after))
        lines.append("\t".join(map(str, fields)) + "\n")
    return "".join(lines).encode("ascii")


def compare(*, deps: Path | None = None, frame_path: Path | None = None,
            digest: Path | None = None, fixtures: Path | None = None,
            output: Path | None = None, tools: Path = TOOLS) -> None:
    """Publish the six TSVs only after all three comparisons succeed."""
    saved = {}
    count = 0
    with tempfile.TemporaryDirectory(prefix="fastpq-tape-") as temp:
        binary = Path(temp) / "oracle"
        if fixtures is None:
            if deps is None or frame_path is None or digest is None:
                raise ValueError("live tape replay needs --deps, --frame and --digest")
            compile_probe(deps, binary, tools)
        for case in CASES:
            name = f"tape-{case}-input.tsv"
            target = f"tape-{case}-rows.tsv"
            source = Path(temp) / name
            if fixtures is None:
                flags = [] if case == "core" else [f"--{case}"]
                rust = subprocess.check_output([binary, frame_path, digest, source, *flags])
            else:
                source.write_bytes((fixtures / name).read_bytes())
                rust = (fixtures / target).read_bytes()
            data = source.read_bytes()
            if rust != expected_rows(case, data):
                raise ValueError(f"{case} Rust rows disagree with typed input")
            lean = subprocess.check_output(
                ["lean", "-j1", str(tools / "FastpqTapeReplay.lean")],
                env={**os.environ, "FASTPQ_TAPE_CASE": case, "FASTPQ_TAPE_INPUT": str(source)}, stdin=subprocess.DEVNULL)
            if rust != lean:
                offset = next((i for i, (a, b) in enumerate(zip(rust, lean)) if a != b),
                              min(len(rust), len(lean)))
                raise ValueError(f"{case} Rust and Lean differ at byte {offset}")
            saved[name], saved[target] = data, rust
            count += len(rust.splitlines())
    report = (f"Matched {count} prepared rows across the Core capture and two synthetic tapes "
              "including scale 28 and retirement.")
    if output is not None:
        output.mkdir(parents=True, exist_ok=True)
        for name, data in saved.items():
            (output / name).write_bytes(data)
        (output / "tape-comparison.log").write_text(report + "\n", encoding="ascii")
    print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--deps", type=Path, help="directory of compiled Rust dependencies")
    mode.add_argument("--fixtures", type=Path, help="replay the six retained tape TSVs")
    parser.add_argument("--frame", type=Path, help="complete Core capture frame")
    parser.add_argument("--digest", type=Path, help="file containing its marked hash in hex")
    parser.add_argument("--output", type=Path, help="directory for exact pairs and report")
    parser.add_argument("--tools", type=Path, default=TOOLS, help="path to the Lean tools")
    args = parser.parse_args()
    if args.deps and not (args.frame and args.digest):
        parser.error("--deps requires --frame and --digest")
    if args.fixtures and (args.frame or args.digest):
        parser.error("--fixtures excludes --frame and --digest")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled FastpqFundedTape module")
    compare(deps=args.deps, frame_path=args.frame, digest=args.digest, fixtures=args.fixtures,
            output=args.output, tools=args.tools)


if __name__ == "__main__":
    main()
