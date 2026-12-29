#!/usr/bin/env python3
"""Compare compact Signature and TransactionSignature decoding with Lean."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
from random import Random
import subprocess
import tempfile

from fastpq_ledger_reveal import FIXTURE, libraries, wire
from fastpq_manifest_replay import TOOLS, build_output

Vectors = dict[str, tuple[str, bytes]]


def compact(n: int) -> bytes:
    """Encode an unsigned field length, including oversized negative-test values."""
    if n < 0:
        raise ValueError("negative length")
    out = bytearray()
    while n >= 128:
        out.append(128 | (n & 127))
        n >>= 7
    out.append(n)
    return bytes(out)


def sequence(payload: bytes) -> bytes:
    """The count is fixed-width even under COMPACT_LEN."""
    return len(payload).to_bytes(8, "little") + b"".join(bytes((1, x)) for x in payload)


def wrap(body: bytes) -> bytes:
    return compact(len(body)) + body


def vectors(transaction: bytes) -> Vectors:
    """Exercise the inner sequence (I) and the wrapped transaction field (T)."""
    # Version, outer length, inner length, then the 136-byte sequence.
    raw = transaction[5:141]
    payload = raw[9::2]
    if (len(payload) != 64 or not any(payload) or sequence(payload) != raw or
            transaction[:141] != b"\x01" + wrap(wrap(raw))):
        raise ValueError("unexpected signed transfer signature field")

    rows: Vectors = {}

    def pair(label: str, body: bytes) -> None:
        rows[f"i-{label}"] = ("I", body)
        rows[f"t-{label}"] = ("T", wrap(body))

    pair("transfer", raw)
    pair("empty-input", b"")
    pair("empty-payload", sequence(b""))
    # At length 60 the wrapped field needs a second length byte.
    for n in (1, 2, 3, 7, 8, 15, 16, 31, 32, 47, 48, 59, 60, 63, 64, 65, 66,
              71, 72, 95, 96, 127, 128, 129, 255, 256, 257, 512, 1024):
        pair(f"zero-{n}", sequence(bytes(n)))
        pair(f"first-{n}", sequence(b"\x01" + bytes(n - 1)))
        pair(f"last-{n}", sequence(bytes(n - 1) + b"\xff"))
        pair(f"pattern-{n}", sequence(bytes((7 + 19 * i) % 256 for i in range(n))))

    for i in range(len(raw)):
        pair(f"cut-{i}", raw[:i])
    framed = wrap(raw)
    for i in range(len(framed)):
        rows[f"t-outer-cut-{i}"] = ("T", framed[:i])
    for n in (0, 1, 2, 62, 63, 65, 66, 127, 128, 129, 255, 256, 65535,
              2**32, 2**63 - 1, 2**63, 2**64 - 1):
        pair(f"count-{n}", n.to_bytes(8, "little") + raw[8:])

    # Include the canonical one-byte prefix as a control at each position.
    for i in (0, 32, 63):
        pos = 8 + 2 * i
        left, right = raw[:pos], raw[pos + 1:]
        for v in range(256):
            pair(f"prefix-{i}-{v}", left + bytes([v]) + right)
        for n in range(1, 12):
            overlong = b"\x81" + b"\x80" * (n - 1) + b"\0"
            pair(f"prefix-{i}-long-{n}", left + overlong + right)
        for n in (128, 255, 256, 2**32, 2**63, 2**64 - 1, 2**64, 2**70):
            pair(f"prefix-{i}-wide-{n}", left + compact(n) + right)
    for i in range(64):
        pos = 9 + 2 * i
        pair(f"payload-{i}", raw[:pos] + bytes([raw[pos] ^ 255]) + raw[pos + 1:])
    for suffix in (b"\0", b"\1", b"\xff", b"\x01\xff", raw):
        label = f"{suffix[0]}-{len(suffix)}"
        pair(f"trailing-{label}", raw + suffix)
        rows[f"t-outer-extra-{label}"] = ("T", framed + suffix)
    for n in (0, 1, 127, 128, 135, 136, 137, 255, 256, 2**63, 2**64 - 1, 2**64):
        rows[f"t-outer-len-{n}"] = ("T", compact(n) + raw)
    for n in range(1, 13):
        overlong = b"\x88\x81" + b"\x80" * (n - 1) + b"\0"
        rows[f"t-outer-overlong-{n}"] = ("T", overlong + raw)

    pair("dense", raw[:8] + payload)
    pair("fixed-elements", raw[:8] + b"".join((1).to_bytes(8, "little") + bytes([x])
                                               for x in payload))
    rng = Random(706)
    for i in range(256):
        body = bytearray(sequence(rng.randbytes(rng.randrange(1, 100))))
        pos = rng.randrange(len(body))
        body[pos] ^= rng.randrange(1, 256)
        pair(f"mutate-{i}", bytes(body))
    return rows


def generate(deps: Path, folder: Path, rows: Vectors) -> str:
    """Feed both compiled Rust readers the exact labeled inputs used by Lean."""
    binary = folder / "signature"
    build_output(["rustc", "--edition=2024", *libraries(deps),
                  str(TOOLS / "FastpqSignatureCursor.rs"), "-o", str(binary)])
    path = folder / "input"
    with path.open("w", encoding="ascii") as out:
        for label, (kind, raw) in rows.items():
            print(label, kind, *raw, file=out)
    with path.open("rb") as source:
        return subprocess.check_output([binary], stdin=source, text=True)


def validate(rows: Vectors, output: str) -> None:
    """Check every label, the returned bytes and the separate 64-byte policy."""
    lines = output.splitlines()
    if not rows or len(lines) != len(rows):
        raise ValueError("incomplete signature replay")
    for (label, (kind, raw)), line in zip(rows.items(), lines):
        parts = line.split()
        if len(parts) != 4 or parts[:2] != [label, kind]:
            raise ValueError(f"wrong signature row for {label}")
        owner, observed = parts[2:]
        if owner == "-":
            if observed != "-" or label in ("i-transfer", "t-transfer"):
                raise ValueError(f"invalid refusal for {label}")
            continue
        payload = bytes(map(int, owner.split(",")))
        expected = sequence(payload)
        if not any(payload) or raw != (wrap(expected) if kind == "T" else expected):
            raise ValueError(f"wrong decoded bytes for {label}")
        if observed != (owner if kind == "I" or len(payload) == 64 else "-"):
            raise ValueError(f"wrong signature projection for {label}")


def compare(deps: Path, out: Path | None = None) -> None:
    """Run the same corpus through the current Rust artifacts and Lean definitions."""
    rows = vectors(wire(FIXTURE.read_text()))
    with tempfile.TemporaryDirectory(prefix="fastpq-signature-") as tmp:
        folder = Path(tmp)
        rust = generate(deps, folder, rows)
        validate(rows, rust)
        lean = subprocess.check_output(
            ["lean", "--run", str(TOOLS / "FastpqSignatureCursorReplay.lean"), str(folder / "input")],
            text=True,
        )
        validate(rows, lean)
        if rust != lean:
            for label, left, right in zip(rows, rust.splitlines(), lean.splitlines()):
                if left != right:
                    raise ValueError(f"signature readers disagree at {label}")
            raise ValueError("signature replay formatting differs")
        if out is not None:
            out.write_text(rust, encoding="ascii")
    print(f"Matched {len(rows)} compact signature cases ({len(set(rows.values()))} distinct inputs).")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=os.environ.get("FASTPQ_REVEAL_DEPS"))
    parser.add_argument("--output", type=Path, help="retain the checked Rust results")
    args = parser.parse_args()
    if not args.deps:
        parser.error("set FASTPQ_REVEAL_DEPS or pass --deps with the isolated build's debug/deps")
    if not os.environ.get("LEAN_PATH"):
        parser.error("use the payment runner's LEAN_PATH")
    compare(args.deps, args.output)


if __name__ == "__main__":
    main()
