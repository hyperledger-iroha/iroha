#!/usr/bin/env python3
"""Compare ordered commitment bytes from the Rust journal, Python and Lean.

The three cases reuse the typed inputs from fastpq_tape_replay. Live mode
checks a retained Core frame and its leaf. Offline mode checks the saved
triples without loading Rust. Neither mode authenticates a source by itself.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_manifest_replay import TOOLS, build_output
from fastpq_port_replay import marked
from fastpq_tape_replay import CASES, CRATES, OPS, decimal, expected_rows, fixed, frame


DOMAIN = b"fastpq:execution-effects:v1:"
CONTEXT_SCHEMA = bytes.fromhex("9bdee59371f2566e670921064040d4fb")
EFFECT_SCHEMA = bytes.fromhex("e0047ccd5426d347eecb95f43993176b")
TAPE_SCHEMA = bytes.fromhex("52767e55e3d9544c85766cfc3001d19d")
# Root tuple, AccountId and Vec<(AssetId, AssetId, Quantity)> frame identities
# from Core's ordinary, single-leg transfer authorization.
AUTH_SCHEMAS = tuple(map(bytes.fromhex, (
    "6e0184768917631a4bea2e09aca99275", "92429fe2c0f01e280fcdbc3cf774225f",
    "862a7d77075d4d23ff6c1261db027811", "270151d3f06b443e3a54d575dab4cece",
    "60e81473aed0a1276f1c5776d0f69c38", "9b066874ed19f36a0dfee99a598db780",
)))


def compile_probe(deps: Path, binary: Path, tools: Path = TOOLS) -> None:
    flags = ["-L", f"dependency={deps.resolve()}"]
    for name in CRATES:
        libs = list(deps.glob(f"lib{name}-*.rlib"))
        if len(libs) != 1:
            raise ValueError(f"expected one {name} library in {deps}")
        flags += ["--extern", f"{name}={libs[0].resolve()}"]
    build_output(["rustc", "--edition=2024", "-Dwarnings", *flags,
                  str(tools / "FastpqJournalOracle.rs"), "-o", str(binary)])


def field(data: bytes) -> bytes:
    """Compact Norito field with its unsigned LEB128 size."""
    n = len(data)
    prefix = bytearray()
    while n >= 128:
        prefix.append(128 | (n & 127))
        n >>= 7
    prefix.append(n)
    return bytes(prefix) + data


def fields(*parts: bytes) -> bytes:
    return b"".join(map(field, parts))


def le(n: int, width: int = 4) -> bytes:
    return n.to_bytes(width, "little")


def context(data: bytes) -> bytes:
    if data.count(b"\n") != 1 or not data.endswith(b"\n") or b"\r" in data:
        raise ValueError("expected one context row")
    network, height, entry, kind, lane, incarnation, space = data[:-1].decode("ascii").split("\t")
    genesis, key = fixed(network, 32), fixed(entry, 32)
    if not (genesis[-1] & key[-1] & 1) or not decimal(height, 64):
        raise ValueError("invalid context hashes or height")
    source = fields(genesis, le(int(height), 8))
    if lane == "-" and incarnation == "-":
        route = le(0)
    else:
        token = fixed(incarnation, 32)
        if not token[-1] & 1:
            raise ValueError("invalid lane incarnation")
        route = le(1) + field(fields(field(le(decimal(lane, 32))), token))
    identity = fields(key, le(decimal(kind, 1)), route, field(le(decimal(space, 64), 8)))
    return fields(source, identity)


def quantity(n: str, scale: str) -> bytes:
    """Signed little-endian BigInt needs a sign bit, except for the empty zero."""
    value, s = decimal(n, 511), decimal(scale, 5)
    if s > 28 or (s and value % 10 == 0):
        raise ValueError("noncanonical quantity")
    length = (value.bit_length() + 8) // 8 if value else 0
    return fields(le(length) + le(value, length), le(s))


def asset(cols: list[str]) -> bytes:
    return fields(definition(cols), field(fixed(cols[0], 32)))


def definition(cols: list[str]) -> bytes:
    return b"".join(bytes((1, b)) for b in fixed(cols[2], 16))


def account(cols: list[str]) -> bytes:
    return le(50, 8) + fixed(cols[1], 50)


def scope(cols: list[str]) -> bytes:
    return le(0) if cols[3] == "-" else le(1) + field(field(le(decimal(cols[3], 64), 8)))


def balance(cols: list[str]) -> bytes:
    return fields(asset(cols), account(cols), scope(cols))


def direct_purpose(row: list[str]) -> bytes:
    """Core's transaction_user('asset transfer') binds resolved IDs and original amount."""
    def asset_id(cols: list[str]) -> bytes:
        return fields(account(cols), definition(cols), scope(cols))

    left, right = row[4:8], row[8:12]
    actor = account(left)
    leg = fields(asset_id(left), asset_id(right), quantity(*row[12:14]))
    parts = (
        fields(field(b"user"), b"\x01" + field(actor)),
        fields(field(b"transaction"), field(b"asset transfer"), le(0, 8)),
        fields(field(b"User"), le(0, 8)),
        fields(field(b"Enforce"), field(b"implicit-receive")),
        actor,
        le(1, 8) + field(leg),
    )
    preimage = bytearray(b"iroha:fastpq:quantity-authorization:v1\0")
    for schema, part in zip(AUTH_SCHEMAS, parts, strict=True):
        encoded = frame(schema, part)
        if schema == AUTH_SCHEMAS[4]:
            # The standalone AccountId frame advertises the fixed layout.
            encoded = encoded[:39] + b"\0" + encoded[40:]
        preimage.extend(le(len(encoded), 8) + encoded)
    return marked(bytes(preimage))


def effect(row: list[str]) -> bytes:
    kind = row[1]
    if kind == "retire":
        facts = asset(row[4:8])
    else:
        facts = field(balance(row[4:8]))
        if kind == "transfer":
            facts += field(balance(row[8:12]))
        facts += b"".join(field(quantity(row[i], row[i+1])) for i in range(12, 22, 2))
    tagged = le(OPS.index(kind)) + field(facts)
    return fields(le(int(row[0])), fixed(row[2], 32), fixed(row[3], 32), tagged)


def expected_journal(case: str, data: bytes, source: bytes) -> bytes:
    """Check the typed chronology, then rebuild every original frame and prefix."""
    expected_rows(case, data)
    raw = context(source)
    encoded = frame(CONTEXT_SCHEMA, raw)
    digest = marked(DOMAIN + b"context|" + encoded)
    chain = marked(DOMAIN + b"empty|")
    lines = [f"context\t{raw.hex()}\t{encoded.hex()}\t{digest.hex()}\t{chain.hex()}\n"]
    rows = [line.split("\t") for line in data.decode("ascii").splitlines()]
    bodies = []
    for i, row in enumerate(rows):
        if case == "core" and row[1] == "transfer":
            if row[5] != rows[0][5] or row[3] != direct_purpose(row).hex():
                raise ValueError(f"unexpected Core transfer authorization at ordinal {i}")
        body = effect(row)
        bodies.append(body)
        wire = frame(EFFECT_SCHEMA, body)
        item = marked(DOMAIN + b"effect|" + wire)
        chain = marked(DOMAIN + b"step|" + chain + le(i) + item)
        lines.append(f"effect\t{i}\t{body.hex()}\t{wire.hex()}\t{item.hex()}\t{chain.hex()}\n")
    tape = fields(raw, le(len(rows), 8) + fields(*bodies))
    total = marked(DOMAIN + b"source|" + digest + le(len(rows)) + chain)
    lines.append(f"tape\t{tape.hex()}\t{frame(TAPE_SCHEMA, tape).hex()}\t{total.hex()}\n")
    return "".join(lines).encode("ascii")


def compare(*, deps: Path | None = None, frame_path: Path | None = None,
            digest: Path | None = None, fixtures: Path | None = None,
            output: Path | None = None, tools: Path = TOOLS) -> None:
    """Publish checked triples after all independent comparisons succeed."""
    saved = {}
    with tempfile.TemporaryDirectory(prefix="fastpq-journal-") as temp:
        binary = Path(temp) / "oracle"
        if fixtures is None:
            if deps is None or frame_path is None or digest is None:
                raise ValueError("live journal replay needs --deps, --frame and --digest")
            compile_probe(deps, binary, tools)
        for case in CASES:
            tape = Path(temp) / f"tape-{case}-input.tsv"
            ctx = Path(temp) / f"journal-{case}-context.tsv"
            target = f"journal-{case}-rows.tsv"
            if fixtures is None:
                flags = [] if case == "core" else [f"--{case}"]
                rust = subprocess.check_output([binary, frame_path, digest, tape, ctx, *flags])
            else:
                tape.write_bytes((fixtures / tape.name).read_bytes())
                ctx.write_bytes((fixtures / ctx.name).read_bytes())
                rust = (fixtures / target).read_bytes()
            data, source = tape.read_bytes(), ctx.read_bytes()
            if rust != expected_journal(case, data, source):
                raise ValueError(f"{case} Rust journal disagrees with typed input and context")
            env = {**os.environ, "FASTPQ_TAPE_INPUT": str(tape), "FASTPQ_TAPE_CASE": case,
                   "FASTPQ_JOURNAL_CONTEXT": str(ctx)}
            lean = subprocess.check_output(["lean", "-j1", str(tools / "FastpqJournalReplay.lean")],
                                           env=env, stdin=subprocess.DEVNULL)
            if lean != rust:
                offset = next((i for i, (a, b) in enumerate(zip(rust, lean)) if a != b),
                              min(len(rust), len(lean)))
                raise ValueError(f"{case} Rust and Lean differ at byte {offset}")
            saved[tape.name], saved[ctx.name], saved[target] = data, source, rust
    count = sum(map(len, CASES.values()))
    report = (f"Matched {count} effects and all journal prefixes across three tapes. "
              "Checked both Core transfer authorization digests.")
    if output is not None:
        for name in CASES:
            path = output / f"tape-{name}-input.tsv"
            if path.exists() and path.read_bytes() != saved[path.name]:
                raise ValueError(f"{name} input differs from the existing tape replay")
        output.mkdir(parents=True, exist_ok=True)
        for name, data in saved.items():
            (output / name).write_bytes(data)
        (output / "journal-comparison.log").write_text(report + "\n", encoding="ascii")
    print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--deps", type=Path, help="directory of compiled Rust dependencies")
    mode.add_argument("--fixtures", type=Path, help="replay the nine retained TSVs")
    parser.add_argument("--frame", type=Path, help="complete Core capture frame")
    parser.add_argument("--digest", type=Path, help="file containing its marked hash in hex")
    parser.add_argument("--output", type=Path, help="directory for checked triples and report")
    parser.add_argument("--tools", type=Path, default=TOOLS, help="path to the Lean tools")
    args = parser.parse_args()
    if args.deps and not (args.frame and args.digest):
        parser.error("--deps requires --frame and --digest")
    if args.fixtures and (args.frame or args.digest):
        parser.error("--fixtures excludes --frame and --digest")
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled journal modules")
    compare(deps=args.deps, frame_path=args.frame, digest=args.digest, fixtures=args.fixtures,
            output=args.output, tools=args.tools)


if __name__ == "__main__":
    main()
