#!/usr/bin/env python3
"""Exercise both compiled bundle schemas and the Lean reader on the same bytes."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_norito_replay import ROOT, BACKEND
from fastpq_manifest_replay import build_output

RUNNER = ROOT / "formal/lean/tools/FastpqIteratorWireReplay.lean"
FIXTURE = r'''
fn main() {
    let dir = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    for n in [1usize, 2, 5, 128] {
        let roots: Vec<[u8;32]> = (1..n).map(|i| [(2*i - 1) as u8;32]).collect();
        let segments: Vec<Vec<u8>> = (0..n).map(|i| {
            let length = if n == 128 { i+1 } else { [1,119,120,16375,16376][i] };
            (0..length).map(|j| (j + 3*i) as u8).collect()
        }).collect();
        macro_rules! check {
            ($ty:ident, $name:literal) => {{
                let frame = $ty {version: 1, intermediate_roots: roots.clone(), segments: segments.clone()};
                let bs = norito::encode_canonical(&frame).unwrap();
                assert_eq!(norito::canonical_frame_len(&frame).unwrap(),bs.len());
                assert_eq!(norito::decode_canonical::<$ty>(&bs).unwrap(),frame);
                std::fs::write(dir.join(format!("{}-{n}.bin", $name)),bs).unwrap();
            }};
        }
        check!(AxtBundleWire,"axt");
        check!(EffectBundleWire,"effect");
    }
}
'''


def declaration(text: str, name: str) -> str:
    """Retain the actual schema, field order and derives, stripping visibility."""
    if text.count("struct " + name + " {") != 1:
        raise ValueError("ambiguous wire declaration")
    at = text.index("struct " + name + " {")
    start = text.rindex("#[derive(", 0, at)
    end = text.index("\n}", at) + 2
    decl = text[start:end]
    if "NoritoDeserialize" not in decl or "NoritoSerialize" not in decl:
        raise ValueError("missing production derives")
    return decl.replace("pub(in crate::backend) ", "").replace("pub(super) ", "")


def source() -> str:
    """Compile the two declarations from the current checkout."""
    return "\n".join(["//! Bundle wire fixtures for formal replay.",
                      "use norito::{NoritoDeserialize, NoritoSerialize};",
                      declaration((BACKEND / "compact_bundle.rs").read_text(), "AxtBundleWire"),
                      declaration((BACKEND / "compact_bundle/execution_effect.rs").read_text(),
                                  "EffectBundleWire"), FIXTURE])


def oracle(directory: Path, lib: Path) -> None:
    """Use the selected checkout's compiled Norito library."""
    unit = directory / "oracle.rs"
    binary = directory / "oracle"
    unit.write_text(source())
    build_output(["rustc", "--edition=2024", str(unit), "-L",
                  f"dependency={lib.resolve().parent}", "--extern",
                  f"norito={lib.resolve()}", "-o", str(binary)])
    subprocess.run([str(binary), str(directory)], check=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--norito", type=Path, required=True)
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("the payment runner sets LEAN_PATH")
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        oracle(folder, args.norito)
        subprocess.run(["lean", str(RUNNER)], check=True, cwd=ROOT,
                       env={**os.environ, "FASTPQ_ITERATOR_FIXTURES": str(folder)})


if __name__ == "__main__":
    main()
