#!/usr/bin/env python3
"""Compare the two typed Rust bundle gates with IteratorWire.preflight.

The Rust program checks the counts and typed parts plus the caller's wire
ceiling. Lean reconstructs canonical carriers, including for invalid versions,
and checks both decisions and the exact returned fields. This replay covers
neither decoder allocation accounting nor verification of the segment proofs.
Run with FastpqIteratorWire on LEAN_PATH.
"""

from __future__ import annotations

from dataclasses import dataclass
import os
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

BACKEND = "crates/fastpq_prover/src/backend"
BUNDLE = f"{BACKEND}/compact_bundle.rs"
PROOF = "crates/fastpq_prover/src/proof.rs"
PUBLIC = "crates/fastpq_prover/src/gadgets/public_transfer_statement.rs"
MAX = 2**64 - 1


@dataclass(frozen=True)
class Case:
    """The lengths and marker octets determine identical typed inputs on both sides."""

    name: str
    stage: str = "ok"
    version: int = 1
    count: int = 3
    markers: tuple[int, ...] = (1, 255)
    lengths: tuple[int, ...] = (7, 13, 2)
    segments: int = 128
    wire: int = 65536
    total: int = 65536
    queries: int = 9856
    proof: int = 16376
    per_child: int = 77


CASES = (
    Case("exact", segments=3, total=22, queries=231, proof=13),
    Case("singleton", count=1, markers=(), lengths=(1,), wire=71),
    Case("wire_short", "wire", count=1, markers=(), lengths=(1,), wire=70),
    Case("wire_zero", "wire", wire=0),
    Case("all_empty", "count", count=0, markers=(), lengths=()),
    Case("count_zero", "count", count=0),
    Case("count_max", "count", count=MAX, segments=MAX, queries=MAX),
    Case("segments_short", "count", segments=2),
    Case("segment_cap", count=128, markers=(3,) * 127, lengths=(1,) * 128),
    Case("public_cap", "count", count=129, markers=(3,) * 128, lengths=(1,) * 129,
         segments=129, queries=9933),
    Case("query_short", "count", per_child=76),
    Case("queries_short", "count", queries=230),
    Case("queries_room", queries=232, per_child=78),
    Case("wrong_version_zero", "parts", version=0),
    Case("wrong_version_two", "parts", version=2),
    Case("wrong_version_max", "parts", version=65535),
    Case("count_low", "parts", count=2),
    Case("count_high", "parts", count=4),
    Case("missing_root", "parts", markers=(1,)),
    Case("extra_root", "parts", markers=(1, 3, 5)),
    Case("no_segments", "parts", lengths=()),
    Case("missing_segment", "parts", lengths=(7, 13)),
    Case("extra_segment", "parts", lengths=(7, 13, 2, 1)),
    Case("even_first", "parts", markers=(2, 1)),
    Case("even_last", "parts", markers=(1, 254)),
    Case("even_middle", "parts", count=4, markers=(1, 128, 255), lengths=(1, 2, 3, 4)),
    Case("zero_marker", "parts", markers=(1, 0)),
    Case("odd_markers", markers=(3, 127)),
    Case("duplicate_roots", markers=(255, 255)),
    Case("empty_first", "parts", lengths=(0, 2, 3)),
    Case("empty_middle", "parts", lengths=(1, 0, 3)),
    Case("empty_last", "parts", lengths=(1, 2, 0)),
    Case("proof_short", "parts", proof=12),
    Case("proof_zero", "parts", proof=0),
    Case("total_short", "parts", total=21),
    Case("total_zero", "parts", total=0),
    Case("length_digits", count=5, markers=(1, 3, 5, 7), lengths=(1, 119, 120, 16375, 16376),
         wire=33364, total=32991),
)


def wire_size(case: Case) -> int:
    """Compute the byte count independently of Lean's encoder."""
    def field(n: int) -> int:
        return n + max(1, (n.bit_length() + 6) // 7)

    roots = 8 + len(case.markers) * field(32 * field(1))
    frames = 8 + sum(field(8 + n) for n in case.lengths)
    return 40 + field(2) + field(roots) + field(frames)


HARNESS = r"""
#[derive(Clone, Copy)]
struct VerifyLimits {
    max_transitions: usize, max_batch_bytes: usize, max_proof_bytes: usize, max_queries: usize,
}
impl Default for VerifyLimits {
    fn default() -> Self {
        Self { max_transitions: DEFAULT_MAX_VERIFY_TRANSITIONS,
               max_batch_bytes: DEFAULT_MAX_VERIFY_BATCH_BYTES,
               max_proof_bytes: 0, max_queries: 0 }
    }
}
#[derive(Clone, Copy)]
struct BundleLimits {
    max_segments: usize, max_wire_bytes: usize, max_total_segment_bytes: usize,
    max_total_queries: usize, segment: VerifyLimits,
}
pub enum Error {
    VerifierLimitExceeded { limit: &'static str, actual: usize, max: usize },
    TransferInvariant { details: String },
}
type Result<T> = std::result::Result<T, Error>;

fn sample(name: &str, version: u16, count: usize, markers: &[u8], lengths: &[usize],
          wire_size: usize, policy: [usize; 6]) {
    let [max_segments, max_wire_bytes, max_total_segment_bytes, max_total_queries,
         max_proof_bytes, max_queries] = policy;
    let limits = BundleLimits {
        max_segments, max_wire_bytes, max_total_segment_bytes, max_total_queries,
        segment: VerifyLimits { max_proof_bytes, max_queries, ..Default::default() },
    };
    let roots: Vec<_> = markers.iter().map(|&m| {
        let mut root = [0u8; 32]; root[31] = m; root
    }).collect();
    let frames: Vec<_> = lengths.iter().enumerate().map(|(i, &n)| vec![i as u8; n]).collect();
    let verifier = DeepVerifier;
    let bytes = vec![0u8; wire_size];
    let stage = if check_limit("max_bundle_wire_bytes", bytes.len(), limits.max_wire_bytes).is_err() {
        "wire"
    } else if preflight_count_for(count, limits, verifier).is_err() {
        "count"
    } else if preflight_wire_parts_for(version, &roots, &frames, count, limits, verifier).is_err() {
        "parts"
    } else { "ok" };
    println!("{name} {stage}");
}
fn main() {
    assert_eq!(usize::BITS, 64);
"""


def rust_source(cases: tuple[Case, ...]) -> str:
    """Compile the production gates and helpers with only the fields they read."""
    def item(path: str, name: str) -> str:
        return rust_item(f"{path}::{name}")[2]

    # The outer check is in both callers, outside preflight_wire_parts_for.
    gate = 'check_limit("max_bundle_wire_bytes", bytes.len(), limits.max_wire_bytes)?;'
    for path, name in ((BUNDLE, "fn verify_axt_transfer_bundle_with<"),
                       (f"{BACKEND}/compact_bundle/execution_effect.rs", "fn verify(")):
        if gate not in item(path, name):
            raise ValueError(f"review wire ceiling in {path}")
    if "max_transitions: DEFAULT_MAX_VERIFY_TRANSITIONS," not in item(
            PROOF, "impl Default for VerifyLimits {"):
        raise ValueError("review default transition limit")
    sections = [
        "//! Typed FASTPQ compact bundle preflight replay.",
        "mod fastpq_isi { pub mod resource_limits {",
        item("crates/fastpq_isi/src/resource_limits.rs", "pub const FASTPQ_DEFAULT_MAX_TRANSITIONS_V1:"),
        "} pub mod compact_challenge {",
        item("crates/fastpq_isi/src/compact_challenge.rs", "pub const QUERY_COUNT:"),
        "} } mod deep_geometry { use crate::fastpq_isi;",
        item(f"{BACKEND}/deep_geometry.rs", "const QUERY_COUNT:"),
        "} mod compact_public_api { #[derive(Clone, Copy)] pub struct DeepVerifier; impl DeepVerifier {",
        item(f"{BACKEND}/compact_public_api.rs", "const fn queries("),
        "} } use compact_public_api::DeepVerifier;",
        item(PROOF, "const DEFAULT_MAX_VERIFY_TRANSITIONS:"),
        item(PROOF, "const DEFAULT_MAX_VERIFY_BATCH_BYTES:"),
        item(PUBLIC, "pub struct PublicTransferLimits {"),
        item(PUBLIC, "impl Default for PublicTransferLimits {"),
        item(BUNDLE, "const VERSION:"),
        *(item(BUNDLE, f"fn {name}(") for name in
          ("shape", "check_limit", "preflight_count_for", "preflight_wire_parts_for")),
        HARNESS,
    ]
    for c in cases:
        sections.append(
            f'sample("{c.name}",{c.version},{c.count},&{list(c.markers)},&{list(c.lengths)},'
            f'{wire_size(c)},[{c.segments},{c.wire},{c.total},{c.queries},{c.proof},{c.per_child}]);'
        )
    return "\n".join([*sections, "}"])


def rust_results(directory: Path, cases: tuple[Case, ...]) -> list[str]:
    """Run all vectors in a single rustc build. The stage names detect skipped checks."""
    unit, binary = directory / "preflight.rs", directory / "preflight"
    unit.write_text(rust_source(cases))
    subprocess.run(["rustc", "--edition=2024", str(unit), "-o", str(binary)], check=True)
    return subprocess.check_output([str(binary)], text=True).splitlines()


LEAN = r'''import FastpqIteratorWire
open Fastpq.Security
open Fastpq.Security.IteratorWire
open Fastpq.Security.Native.Abi (Relation)

private def sample (tag : String) (version count : Nat) (markers : List UInt8)
    (sizes : List Nat) (wireSize : Nat) (limits : Limits) (proof queries : Nat)
    (accepted : Bool) : IO Unit := do
  let roots := markers.map fun m => (Vector.replicate 32 (0 : UInt8)).set 31 m
  let frames := sizes.zipIdx.map fun (n,i) => List.replicate n i.toUInt8
  let w : Bundle := ⟨roots,frames⟩
  let l : Codegen.Segment := ⟨256,262144,proof,5,queries,256,77,16,301,5000000⟩
  let payload := body.put (version,roots,frames)
  for (route,r) in [("axt",Relation.transfer),("effect",Relation.effect)] do
    let bs := StatementBinding.frame (schema r) payload
    unless bs.length == wireSize do throw (IO.userError s!"{tag}/{route} length mismatch")
    let actual := preflight r limits l count bs
    let expected := if accepted then some w else none
    unless actual == expected do
      throw (IO.userError s!"{tag}/{route} Rust {accepted}, Lean {actual.isSome}, check payload")

#eval do'''


def lean_source(cases: tuple[Case, ...], results: list[str]) -> str:
    """Check each measured Rust decision on both canonical Lean schema encodings."""
    lines = [LEAN]
    if len(cases) != len(results):
        raise ValueError(f"expected {len(cases)} decisions, rustc returned {len(results)}")
    for c, row in zip(cases, results):
        if row != f"{c.name} {c.stage}":
            raise ValueError(f"expected {c.name} {c.stage}, rustc returned {row!r}")
        accepted = str(row.endswith(" ok")).lower()
        lines.append(
            f'  sample "{c.name}" {c.version} {c.count} {list(c.markers)} {list(c.lengths)} '
            f'{wire_size(c)} ⟨{c.segments},{c.wire},{c.total},{c.queries}⟩ '
            f'{c.proof} {c.per_child} {accepted}'
        )
    lines.append(f'  IO.println "Matched {len(cases)} Rust preflight vectors on each of two schemas."')
    return "\n".join(lines) + "\n"


def main() -> None:
    if not os.environ.get("LEAN_PATH"):
        raise SystemExit("build FastpqIteratorWire and set LEAN_PATH before this replay")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        runner = folder / "BundlePreflight.lean"
        runner.write_text(lean_source(CASES, rust_results(folder, CASES)))
        subprocess.run(["lean", "-j1", str(runner)], check=True, cwd=ROOT)


if __name__ == "__main__":
    main()
