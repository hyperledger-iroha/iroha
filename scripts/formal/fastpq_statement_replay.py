#!/usr/bin/env python3
"""Compare q77 sealed statement bytes, context and absorbed prefix with Lean.

Compile the checkout's transfer and framing DTOs, field projections and
canonical encoders against local Norito. The fixture supplies the published
profile descriptor, checked against the transcript known answer. Stop just
before the two sponges consume the prefix.
"""

import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from fastpq_norito_replay import BACKEND, MANIFEST, ROOT, SRC, section

sys.path.append(str(ROOT / "scripts"))
import zk_semantic_profile_reference as reference

CASES = ("absent", "empty", "short", "long")

FIXTURE = r"""
fn limbs(tag: usize) -> DigestLimbs {
    core::array::from_fn(|i| {
        let bytes = core::array::from_fn(|j| (73*tag + 29*(4*i+j)) as u8);
        u32::from_le_bytes(bytes) | if i == 7 { 1<<24 } else { 0 }
    })
}

pub(super) fn run() {
    let dir = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let statement = PublicStatement {
        updates: [
            PublicUpdate { old_leaf: limbs(0), new_leaf: limbs(1), path: 0x89abcdef },
            PublicUpdate { old_leaf: limbs(2), new_leaf: limbs(3), path: 0x10203040 },
        ],
        old_root: limbs(4),
        new_root: limbs(5),
    };
    let bytes: Vec<u8> = (0..16384).map(|i| (i*37) as u8).collect();
    for (tag, caller) in [
        ("absent", None), ("empty", Some(&bytes[..0])),
        ("short", Some(&bytes[..257])), ("long", Some(&bytes[..])),
    ] {
        let bare = bound_statement(&statement, caller).encode();
        let ctx = Context::encode_statement_context(IDENTITY, &bare).unwrap();
        let prefix = Context::new(&ctx).unwrap().0;
        for (stage, data) in [("statement", &bare[..]), ("context", &ctx), ("prefix", &prefix)] {
            std::fs::write(dir.join(format!("{tag}-{stage}.bin")), data).unwrap();
        }
    }
}
}
fn main() { owner::run() }
"""


def constant(text: str, name: str) -> str:
    """Take one constant from the source, including arrays with type-level semicolons."""
    found = re.findall(rf"^(?:pub(?:\(super\))? )?const {name}: [^=]+=[^;]+;", text, re.M)
    if len(found) != 1:
        raise ValueError(f"expected one constant {name}")
    return found[0]


def dto(text: str, name: str, end: str) -> str:
    """Include compiler derives and the original nominal frame identity."""
    marker = f"::{name}\""
    if text.count(marker) != 1:
        raise ValueError(f"expected one DTO {name}")
    start = text.rindex("#[derive(", 0, text.index(marker))
    return text[start:text.index(end, text.index(marker))]


def source() -> str:
    """Keep Rust binding and both framing constructors through prefix serialization."""
    transfer = (BACKEND / "compact_transfer_air.rs").read_text()
    columns = (BACKEND / "compact_public_columns.rs").read_text()
    binding = (BACKEND / "deep_binding.rs").read_text()
    geometry = (BACKEND / "deep_geometry.rs").read_text()
    framing = (BACKEND / "compact_sha3.rs").read_text()
    profile = (BACKEND / "transcript_profile.rs").read_text()
    isi = ROOT / "crates/fastpq_isi/src"
    params = (isi / "params.rs").read_text()
    challenge = (isi / "compact_challenge.rs").read_text()
    smt = (SRC / "gadgets/compact_smt_air.rs").read_text()
    blake = (SRC / "gadgets/compact_blake2b_air.rs").read_text()
    omega = section(params, "pub const FASTPQ_FINAL_V1: StarkParameterSet", "    field:")
    return "\n".join([
        "//! Offline replay of the sealed q77 prefix before sponge absorption.",
        "mod transcript_profile {",
        constant(profile, "FRAMING_VERSION"), constant(profile, "CONSTRUCTION"),
        'pub(super) fn profile() -> &\'static [u8] { include_bytes!("../profile.bin") }',
        """}
mod owner {
use norito::{NoritoSerialize, codec::Encode as NoritoEncode};
type Result<T> = std::result::Result<T, norito::core::Error>;
trait ProfileBytes { fn as_bytes(&self) -> &[u8]; }
impl ProfileBytes for [u8] { fn as_bytes(&self) -> &[u8] { self } }
struct Params { omega_coset: u64 }
const FASTPQ_FINAL_V1: Params = Params {""",
        section(omega, "    omega_coset:", ",") + ", };",
        constant(params, "FASTPQ_CATALOG_V1"),
        constant((SRC / "field.rs").read_text(), "GOLDILOCKS_MODULUS_V1"),
        "use GOLDILOCKS_MODULUS_V1 as MODULUS;",
        "mod fastpq_isi { pub mod compact_challenge {",
        constant(challenge, "QUERY_COUNT"), constant(challenge, "QUERY_CANDIDATES"), "} }",
        "mod compact_blake2b_air {", constant(blake, "COLUMN_COUNT"), "}",
        constant(smt, "COLUMN_COUNT"), constant(smt, "UPDATE_COUNT"),
        section(smt, "pub type DigestLimbs =", "///"),
        section(smt, "/// Exact public leaves", "/// Checked position"),
        constant(transfer, "IDENTITY"),
        dto(transfer, "BoundUpdate", "/// Complete fixed one-delta relation"),
        *[constant(columns, k) for k in ("LAYOUT_ID", "PUBLIC_COLUMN_COUNT", "COMMITTED_COLUMN_COUNT")],
        *[constant(geometry, k) for k in (
            "TRACE_ROWS", "LDE_ROWS", "CONSTRAINTS", "QUERY_COUNT", "QUERY_CANDIDATES",
            "FRI_ARITIES", "FRI_LENGTHS", "FRI_DEGREES", "LDE_ROOT", "COSET_OFFSET")],
        constant(binding, "EXTENSION_NONRESIDUE"),
        section(binding, "pub(super) fn fixed_u32(", "/// Ordinal"),
        dto(binding, "StatementContext", "/// Nominal Norito frame"),
        dto(framing, "PrefixFrame", "/// Nominal Norito frame"),
        "struct Context(Box<[u8]>); impl Context {",
        section(binding, "    fn encode_statement_context(", "    /// Retained shared"),
        section(framing, "    pub(super) fn new(bytes: &[u8])", "    /// Prefix with another"),
        "    fn with_prefix(prefix: &PrefixFrame) -> Result<Self> {",
        section(framing, "        let encoded = norito::encode_canonical(prefix)?.into_boxed_slice();", "        let mut hash"),
        "        Ok(Self(encoded)) } }",
        FIXTURE,
    ])


def descriptor() -> tuple[dict, dict, bytes]:
    """Validate the frozen descriptor against the independent known answer."""
    profile = reference.transcript_profile(json.loads((ROOT / "specs/zk_primitive_workloads.json").read_text()))
    fixture = json.loads((ROOT / "fixtures/fastpq/q77-transcript-profile.json").read_text())
    raw = reference.encode_profile(profile["kind"], profile["name"], profile["parameters"])
    if len(raw) != fixture["profile_frame_bytes"] or reference.profile_identity(raw) != fixture["identity"]:
        raise ValueError("q77 profile differs from its known answer")
    return profile, fixture["inputs"], raw


def execute(work: Path, target: Path | None = None) -> None:
    """Build a disposable crate and compare all twelve byte sequences."""
    (work / "src").mkdir(parents=True, exist_ok=True)
    manifest = work / "Cargo.toml"
    manifest.write_text(MANIFEST.replace("fastpq-norito-replay", "fastpq-statement-replay")
                        % json.dumps(str(ROOT / "crates/norito")))
    (work / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
    (work / "src/main.rs").write_text(source())
    profile, inputs, raw = descriptor()
    (work / "profile.bin").write_bytes(raw)
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    env.setdefault("CARGO_BUILD_JOBS", "4")
    subprocess.run(["cargo", "run", "--offline", "--manifest-path", str(manifest),
                    "--target-dir", str(target or work / "target"), "--", str(work)],
                   env=env, check=True, cwd=ROOT)
    identity = re.search(r'const IDENTITY: &str =\s*"([^"]+)"', (work / "src/main.rs").read_text())[1]
    for tag in CASES:
        bare = (work / f"{tag}-statement.bin").read_bytes()
        model = reference.TranscriptModel(profile, inputs["catalog"], identity, inputs["layout"], bare)
        for stage in ("context", "prefix"):
            if (work / f"{tag}-{stage}.bin").read_bytes() != getattr(model, stage):
                raise ValueError(f"{tag} {stage} differs from independent transcript encoding")
    lean = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Fastpq.Security.StatementBinding"], check=True, cwd=lean)
    subprocess.run(["lake", "env", "lean", "-s", "65536", "--run",
                    "tools/FastpqStatementReplay.lean", str(work)], cwd=lean, check=True)


def main() -> None:
    """Allow separate temporary sources and reusable offline Cargo build outputs."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, help="dedicated replay scratch directory")
    parser.add_argument("--target-dir", type=Path, help="offline Cargo target directory")
    args = parser.parse_args()
    with (nullcontext(args.work) if args.work else tempfile.TemporaryDirectory(prefix="q77-statement-")) as d:
        execute(Path(d).resolve(), args.target_dir and args.target_dir.resolve())


if __name__ == "__main__":
    main()
