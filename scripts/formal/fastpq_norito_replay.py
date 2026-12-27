#!/usr/bin/env python3
"""Replay the compiled q77 compact wire layout in Lean, offline.

Copy the six production DTO declarations, their Norito derives and custom
payload methods into an isolated executable using this checkout's norito.
Only fixture construction, the digest wrapper and error plumbing are local.
The fixture exercises the largest linked frontiers. It is a layout control,
not an authenticated proof. No production verifier or prover is invoked.
"""

import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src"
BACKEND = SRC / "backend"
SCHEMA = "7d784327f5b80fcb04b877cc8bb538c6"
MANIFEST = """[package]
name="fastpq-norito-replay"
version="0.1.0"
edition="2024"
[workspace]
[dependencies]
norito={path=%s}
"""

FIXTURE = r"""
fn digest(tag: usize) -> Digest {
    FastpqCommitmentV1(core::array::from_fn(|i| (tag + 3*i) as u8))
}

fn fp(seed: usize) -> Fp4 {
    Fp4::new([seed as u64, 0, GOLDILOCKS_MODULUS - 1, 17]).unwrap()
}

fn fixture() -> DeepProof {
    let indices = maximal_queries();
    let arities = [16,16,8,8,4];
    let depths = [19,15,12,9,7];
    let sizes = [975,667,436,205,51];
    DeepProof {
        row_root: digest(0),
        quotient_root: digest(1),
        fri_roots: (2..8).map(digest).collect(),
        ood: OodAnswers {
            current: (0..301).map(fp).collect(),
            next: (1000..1301).map(fp).collect(),
            quotient: vec![fp(2000),fp(2001)],
        },
        rows: indices.iter().map(|&q| RowOpening {
            index: q as u32,
            values: RowValues(core::array::from_fn(|i| (q + i) as u64)),
        }).collect(),
        quotients: indices.iter().map(|&q| QuotientMaskOpening {
            index: q as u32,
            low: fp(q),
            high: fp(q+1),
            composition_mask: fp(q+2),
        }).collect(),
        row_siblings: (0..1283).map(|i| digest(i+11)).collect(),
        quotient_siblings: (0..1283).map(|i| digest(i+12)).collect(),
        rounds: (0..5).map(|j| {
            let mut groups: Vec<_> = indices.iter().map(|q| q % (1 << depths[j])).collect();
            groups.sort_unstable();
            groups.dedup();
            assert_eq!(groups.len(), QUERY_COUNT);
            FriRound {
                groups: groups.iter().map(|&g| FriGroup {
                    index: g as u32,
                    values: FriValues::omit(&(0..arities[j]).map(|k| fp(g+k)).collect::<Vec<_>>(),0).unwrap(),
                }).collect(),
                siblings: (0..sizes[j]).map(|i| digest(i+20+j)).collect(),
            }
        }).collect(),
        terminal: (9000..9128).map(fp).collect(),
    }
}

pub(crate) fn run() {
    let proof = fixture();
    assert_eq!(FP4_NON_RESIDUE_V1, 7);
    let first = &proof.rounds[0].groups[0];
    assert_eq!(first.values.expand(0, Fp4::ONE).unwrap()[1], fp(first.index as usize + 1));
    let wire = norito::encode_canonical(&proof).unwrap();
    assert_eq!(wire.len(), 500084);
    let limits = norito::DecodeLimits::new(1283,wire.len(),6182,8*1024*1024,16);
    let decode = |cap| norito::decode_canonical_with_limits::<DeepProof>(
        &wire,norito::DecodeLimits::new(1283,wire.len(),6182,cap,16));
    let (decoded, usage) = norito::core::with_decode_limits_measured(limits, || decode(8*1024*1024));
    assert_eq!(proof, decoded.unwrap());
    let charged = usage.total_allocated_bytes();
    let elements = usage.total_elements();
    assert_eq!(decode(charged).unwrap(), proof);
    assert!(decode(charged - 1).is_err());
    let outer = |bytes| norito::DecodeLimits::new(1283,wire.len(),6182,bytes,16);
    let nested = |cap| norito::core::with_decode_limits_measured(outer(cap), || decode(charged));
    let (exact, measured) = nested(charged);
    assert_eq!(exact.unwrap(), proof);
    assert_eq!(measured, usage);
    assert!(nested(charged - 1).0.is_err());
    let at = |n, count, depth| norito::decode_canonical_with_limits::<DeepProof>(
        &wire, norito::DecodeLimits::new(n, wire.len(), count, charged, depth));
    assert_eq!(at(1283, elements, 6).unwrap(), proof);
    assert!(at(1283, elements, 5).is_err());
    assert!(at(1283, elements - 1, 6).is_err());
    assert!(at(1282, elements, 6).is_err());
    use std::mem::size_of;
    let layout = [size_of::<RowOpening>(), size_of::<QuotientMaskOpening>(), size_of::<FriGroup>(),
        size_of::<FriRound>(), size_of::<Digest>(), size_of::<Fp4>(), size_of::<norito::core::SequenceSpan>()];
    assert_eq!(layout, [2416, 104, 496, 48, 32, 32, 16]);
    println!("q77 layout {layout:?}, {charged} bytes, {elements} elements");
    std::fs::write(std::env::args_os().nth(2).unwrap(), format!("{charged} {elements}")).unwrap();
    let mut bad = wire[norito::core::Header::SIZE..].to_vec();
    assert_eq!(bad[0],32);
    bad[0] = 31;
    let changed = norito::core::frame_bare_with_header_flags::<DeepProof>(
        &bad, norito::core::default_encode_flags()).unwrap();
    assert!(norito::decode_canonical::<DeepProof>(&changed).is_err());
    let mut invalid = [0u8;32];
    invalid[..8].copy_from_slice(&GOLDILOCKS_MODULUS.to_le_bytes());
    assert!(norito::core::decode_field_canonical::<Fp4>(&invalid).is_err());
    assert!(norito::core::decode_field_canonical::<FriValues>(&[4,0]).is_err());
    std::fs::write(std::env::args_os().nth(1).unwrap(), wire).unwrap();
}
}
}
fn main() { backend::deep_proof::run() }
"""


def section(text: str, start: str, end: str) -> str:
    """Select complete neighboring declarations, rejecting ambiguous starts."""
    if text.count(start) != 1:
        raise ValueError(f"expected one Rust declaration beginning {start}")
    begin = text.index(start)
    return text[begin:text.index(end, begin)]


def source() -> str:
    """Keep the production DTOs and all custom payload methods verbatim."""
    proof = (BACKEND / "deep_proof.rs").read_text()
    tests = (BACKEND / "deep_proof/tests.rs").read_text()
    digest = (ROOT / "crates/iroha_data_model/src/fastpq/commitment.rs").read_text()
    fp = (SRC / "field.rs").read_text()
    row = (BACKEND / "deep_proof/row_values.rs").read_text()
    fiber = (BACKEND / "deep_proof/fri_values.rs").read_text()
    return "\n".join([
        """//! Deterministic compact frame fixture.
mod backend { pub(crate) mod deep_proof {
use norito::{NoritoDeserialize, NoritoSerialize, DeserializePayload, SerializePayload};
use std::ops::Deref;
const COMMITTED_COLUMN_COUNT: usize = 301;
const QUERY_COUNT: usize = 77;
const LDE_ROWS: usize = 8388608;
const GOLDILOCKS_MODULUS: u64 = 0xffff_ffff_0000_0001;
type Result<T,E = &'static str> = std::result::Result<T, E>;
fn shape(msg: &'static str) -> &'static str { msg }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct FastpqCommitmentV1([u8;32]);
impl FastpqCommitmentV1 { const BYTES: usize = 32; }
type Digest = FastpqCommitmentV1;
type Fp4 = GoldilocksFp4V1;
""",
        section(digest, "impl norito::core::SerializePayload for FastpqCommitmentV1",
                "impl norito::json::FastJsonWrite"),
        section(fp, "pub const GOLDILOCKS_MODULUS_V1:", "impl zeroize::Zeroize"),
        section(fp, "impl GoldilocksFp4V1 {", "    /// Embed one base-field"),
        section(fp, "    /// Encode four canonical", "    #[cfg(test)]"), "}",
        section(fp, "impl SerializePayload for GoldilocksFp4V1", "/// `2^64 mod p`"),
        section(row, "#[derive(", "    /// Construct only"), "}",
        row[row.index("impl norito::core::SerializePayload for RowValues"):],
        section(fiber, "#[allow(", "#[cfg(test)]"),
        section(fiber, "impl norito::core::SerializePayload for FriValues", "#[cfg(test)]"),
        section(proof, "/// Sole canonical frame", "/// Fixed-profile plans"),
        section(tests, "fn maximal_queries()", "fn fixture("),
        FIXTURE,
    ])


def execute(work: Path) -> None:
    """Build in an isolated target and check the resulting frame in Lean."""
    (work / "src").mkdir(parents=True, exist_ok=True)
    (work / "src/main.rs").write_text(source(), encoding="utf-8")
    manifest = work / "Cargo.toml"
    manifest.write_text(MANIFEST % json.dumps(str(ROOT / "crates/norito")), encoding="utf-8")
    (work / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
    frame = work / "proof.bin"
    usage = work / "usage.txt"
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    env.setdefault("CARGO_BUILD_JOBS", "4")
    subprocess.run(["cargo", "run", "--offline", "--manifest-path", str(manifest),
                    "--target-dir", str(work / "target"), "--", str(frame), str(usage)],
                   env=env, check=True, cwd=ROOT)
    wire = frame.read_bytes()
    if wire[6:22].hex() != SCHEMA or len(wire) != 500084:
        raise ValueError("wrong proof schema or extent")
    lean = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Fastpq.Security.NoritoScopeTrace"], check=True, cwd=lean)
    subprocess.run(["lake", "env", "lean", "-s", "65536", "--run",
                    "tools/FastpqNoritoReplay.lean", str(frame), str(usage)], cwd=lean, check=True)


def main() -> None:
    """Optionally retain a dedicated build directory for repeated checks."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, help="dedicated replay scratch directory")
    args = parser.parse_args()
    with (nullcontext(args.work) if args.work else tempfile.TemporaryDirectory(prefix="q77-norito-")) as d:
        execute(Path(d).resolve())


if __name__ == "__main__":
    main()
