#!/usr/bin/env python3
"""Compare the serial verifier's local allocation sizes and completed phase with Lean.

Build the actual fastpq_isi tape decoder and exact items from the prover.
The selector uses a fixed test generator. Only the collected length matters
for the boxed slice. Obtain the niche value from the compiler's store,
without inspecting uninitialized Rust padding.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

from fastpq_opening_heap import item

ROOT = Path(__file__).resolve().parents[2]
PROVER = ROOT / "crates/fastpq_prover/src"
DRIVER = ROOT / "formal/lean/tools/FastpqLocalReplay.lean"

HARNESS = r"""
use fastpq_isi::compact_challenge::{RawTapeMessageV1, RawTapeRoundV1, RawTapeErrorV1, RawTapeV1};
use fastpq_isi::keccak256::{Sha3_256V1, Shake256V1};
use std::sync::Arc;

mod observed {
    use super::*;
    #[derive(Debug)]
    enum BindingError { BaseOod, Exhausted, Tape }
    type Result<T> = std::result::Result<T, BindingError>;
    // ITEMS
    type F = GoldilocksFp4V1;
    #[unsafe(no_mangle)]
    fn completed_phase() -> Phase { Phase::Complete }
    fn mul_mod(x: u64, y: u64) -> u64 {
        ((x as u128 * y as u128) % GOLDILOCKS_MODULUS_V1 as u128) as u64
    }
    fn decode(ordinal: u8) -> Message {
        let r = RawTapeRoundV1::new(ordinal).unwrap();
        let raw: Vec<_> = (0..(r.tape_bytes()/8) as u64).flat_map(u64::to_le_bytes).collect();
        decode_tape(&RawTapeV1::from_bytes(r, &raw).unwrap()).unwrap()
    }
    pub fn report() {
        assert_eq!(size_of::<usize>(), 8);
        let Message::Queries(queries) = decode(10) else { panic!() };
        let Message::Fields(alphas) = decode(2) else { panic!() };
        let trace_current = &alphas[..COMMITTED_COLUMN_COUNT];
        let trace_next = &alphas[..COMMITTED_COLUMN_COUNT];
        let pairs: Vec<[F; 2]> = {
            // PAIRS
            trace
        };
        let period = PHYSICAL_HASH_ROWS;
        let phase_generator = 7_u64;
        // SELECTORS
        let prefix = Arc::new(AbsorbedPrefix {
            encoded: vec![1u8; 17].into_boxed_slice(),
            hash: Sha3_256V1::new(),
            xof: Shake256V1::new(),
        });
        let cloned = prefix.clone();
        println!("{} {} {} {} {} {} {} {} {} {} {} {}",
            pairs.len(), pairs.capacity(), size_of::<[F; 2]>(),
            phase_roots.len(), size_of::<u64>(),
            queries.len(), queries.capacity(), size_of::<u32>(),
            alphas.len(), alphas.capacity(), size_of::<F>(),
            size_of::<AbsorbedPrefix>() + 2 * size_of::<usize>());
        println!("{} {} {}", Arc::strong_count(&prefix), Arc::weak_count(&prefix),
            size_of::<Phase>());
        drop(cloned);
        assert_eq!(Arc::strong_count(&prefix), 1);
        assert!(Arc::try_unwrap(prefix).is_ok());
    }
}
fn main() { observed::report() }
"""


def statement(src: str, start: str, end: str) -> str:
    """Extract one rustfmt statement through its final method call."""
    if src.count(start) != 1:
        raise ValueError(f"expected one {start!r}")
    i = src.index(start)
    return src[i:src.index(end, i) + len(end)]


def source() -> str:
    backend = PROVER / "backend"
    field = (PROVER / "field.rs").read_text()
    binding = (backend / "deep_binding.rs").read_text()
    smt = (PROVER / "gadgets/compact_smt_air.rs").read_text()
    public = (backend / "compact_public_columns.rs").read_text()
    blake = (PROVER / "gadgets/compact_blake2b_air.rs").read_text()
    pairs = statement((backend / "deep_composition.rs").read_text(),
                      "let trace = trace_current", ".collect();")
    selectors = statement((backend / "fixed_schedule.rs").read_text(),
                          "let mut phase_root = 1;", ".into_boxed_slice();")
    parts = [
        "mod compact_blake2b_air {" + item(blake, "pub const COLUMN_COUNT:") + "}",
        item(smt, "pub const COLUMN_COUNT:"), item(smt, "pub const PHYSICAL_HASH_ROWS:"),
        item(public, "pub(super) const PUBLIC_COLUMN_COUNT:"),
        item(public, "pub(super) const COMMITTED_COLUMN_COUNT:"),
        item(field, "pub const GOLDILOCKS_MODULUS_V1:"),
        "#[derive(Clone, Copy)]\n" + item(field, "pub struct GoldilocksFp4V1 {"),
        "impl GoldilocksFp4V1 {\n" + item(field, "    pub fn new(coefficients:") + "\n}",
        "pub(super) struct Round(u8);", item(binding, "enum Phase {"),
        item(binding, "pub(super) enum Message {"), item(binding, "fn decode_tape("),
        item((backend / "compact_sha3.rs").read_text(), "struct AbsorbedPrefix {"),
    ]
    if parts[8] not in binding or "Transcript::new(binding.clone())" not in (
            backend / "deep_engine.rs").read_text():
        raise ValueError("transcript layout or clone changed")
    return (HARNESS.replace("// ITEMS", "\n".join(parts))
            .replace("// PAIRS", pairs).replace("// SELECTORS", selectors))


def phase(ir: str) -> int:
    """Require a single store of a constant at the start of the returned enum."""
    found = re.findall(r"^define [^\n]*@completed_phase\([^\n]*\{\n(.*?)^\}", ir, re.M | re.S)
    if len(found) != 1:
        raise ValueError("expected one completed_phase function")
    stores = re.findall(r"^\s*store .*", found[0], re.M)
    if len(stores) != 1:
        raise ValueError("expected one discriminant store")
    match = re.fullmatch(r"\s*store i64 (-?\d+), ptr %_0, align 8(?:, !dbg ![0-9]+)?", stores[0])
    if not match:
        raise ValueError(f"unrecognized discriminant store {stores[0]!r}")
    return int(match[1]) % (1 << 64)


def observe(work: Path) -> str:
    (work / "src").mkdir()
    (work / "src/main.rs").write_text(source())
    (work / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
    dep = json.dumps(str(ROOT / "crates/fastpq_isi"))
    manifest = work / "Cargo.toml"
    manifest.write_text(
        '[package]\nname="local-records"\nversion="0.1.0"\nedition="2024"\n'
        f'[dependencies]\nfastpq_isi={{path={dep}}}\n'
    )
    target = work / "target"
    subprocess.run(["cargo", "rustc", "--quiet", "--offline", "--manifest-path", manifest,
                    "--target-dir", target, "--", "-A", "dead_code", "-C", "codegen-units=1",
                    "--emit=llvm-ir,link"], check=True, cwd=ROOT)
    ir, = (target / "debug/deps").glob("local_records-*.ll")
    output = subprocess.check_output([target / "debug/local-records"], text=True)
    return f"{output}{phase(ir.read_text())}\n"


def compare(actual: str, expected: str) -> None:
    if actual.split() != expected.split() or len(actual.split()) != 16:
        raise ValueError(f"local record mismatch\nRust {actual}\nLean {expected}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", action="store_true", help="run Lean on the same record fields")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        observed = observe(Path(directory))
    print(observed, end="")
    if args.compare:
        compare(observed, subprocess.check_output(["lean", DRIVER], text=True, cwd=ROOT))
        print("Local buffer lengths, capacities, strides, Arc size, counts and phase matched")


if __name__ == "__main__":
    main()
