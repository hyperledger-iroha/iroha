#!/usr/bin/env python3
"""Compare the compiled commitment operation with Lean on a signed transfer."""

from __future__ import annotations

import argparse
import base64
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_manifest_replay import ROOT, TOOLS, build_output

FIXTURE = ROOT / "fixtures/norito_rpc/iroha_compact_hash_vector.properties"
CRATES = ("iroha_crypto", "iroha_data_model", "iroha_version", "norito")


def wire(text: str) -> bytes:
    """The oracle verifies the signature and round trip of this versioned V1 input."""
    values = [line.partition("=")[2] for line in text.splitlines() if line.startswith("versioned.base64=")]
    if len(values) != 1:
        raise ValueError("expected one signed transaction")
    raw = base64.b64decode(values[0], validate=True)
    if len(raw) != 607 or raw[0] != 1:
        raise ValueError("wrong transfer fixture")
    return raw


def libraries(deps: Path) -> list[str]:
    """Use an isolated locked build and reject stale or ambiguous rlibs."""
    flags = ["-L", f"dependency={deps.resolve()}"]
    for name in CRATES:
        files = list(deps.glob(f"lib{name}-*.rlib"))
        if len(files) != 1:
            raise ValueError(f"expected one {name} library in {deps}")
        flags += ["--extern", f"{name}={files[0].resolve()}"]
    return flags


def validate(text: str, raw: bytes) -> None:
    """Check both framing conventions, the signed alias and all commitments."""
    rows = [bytes.fromhex(x) for x in text.splitlines()]
    if [len(row) for row in rows] != [72, 646] + [32] * 13:
        raise ValueError("incomplete reveal oracle")
    network, signed, *hashes = rows
    for frame, mode in ((network, 0), (signed, 2)):
        if (frame[:6] != b"NRT0\0\0" or frame[39] != mode or
                int.from_bytes(frame[23:31], "little") != len(frame) - 40):
            raise ValueError("noncanonical frame header")
    if signed[40:] != raw[1:]:
        raise ValueError("wrong signed frame")
    if any(h[-1] % 2 != 1 for h in hashes) or len(set(hashes)) != len(hashes):
        raise ValueError("unexpected commitment vectors")


def generate(deps: Path, folder: Path) -> None:
    """Invoke the data model function directly with the active crate identities."""
    folder.mkdir(parents=True, exist_ok=True)
    binary = folder / "check"
    build_output(["rustc", "--edition=2024", *libraries(deps),
                  str(TOOLS / "FastpqLedgerReveal.rs"), "-o", str(binary)])
    data = wire(FIXTURE.read_text())
    path = folder / "tx.bin"
    path.write_bytes(data)
    text = subprocess.check_output([binary, path], text=True)
    validate(text, data)
    (folder / "expected").write_text(text)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", required=True, type=Path)
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("use the payment runner's LEAN_PATH")
    with tempfile.TemporaryDirectory() as tmp:
        generate(args.deps, Path(tmp))
        subprocess.run(["lean", str(TOOLS / "FastpqLedgerRevealReplay.lean")],
                       env={**os.environ, "FASTPQ_REVEAL_FIXTURES": tmp}, check=True)


if __name__ == "__main__":
    main()
