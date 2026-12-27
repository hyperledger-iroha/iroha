#!/usr/bin/env python3
"""Compare the execution-effect context encoders with the Lean binding proof.

Use the production batch and segment types and the borrowed statement serializer.
The leaf, inputs, rows and tape enter this check as already serialized fields.
"""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_norito_replay import BACKEND, MANIFEST, ROOT, SRC, section


PREFIX = r"""
//! Execution-effect frame comparison with opaque inner payloads.
struct Opaque(Vec<u8>);
impl norito::SerializePayload for Opaque {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(),norito::Error> {
        writer.write_all(&self.0)?;
        Ok(())
    }
}
type FastpqPublicInputs = Opaque;
type FastpqOrdinarySourceStatementLeafV1 = Opaque;
type FastpqStateTransition = Opaque;
type FastpqExecutionEffectsV1 = Opaque;
"""

FIXTURE = r"""
fn blob(n: usize, tag: usize) -> Opaque {
    Opaque((0..n).map(|i| (31*i+tag) as u8).collect())
}
fn main() {
    let out = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    for n in [1u32,2,5] {
        let source = blob(173,1);
        let tape = blob(n as usize*413,2);
        let rows: Vec<_> = (0..2*n as usize).map(|i| blob(127+i,i+3)).collect();
        let statement = SourceExecutionEffectStatement {
            public_inputs: blob(156,4), ordering_hash: [17;32],
            transitions: &rows, effects: &tape,
        };
        let roots: Vec<[u8;32]> = (1..n).map(|i| [2*i as u8+1;32]).collect();
        let bound = BoundBatchContext {
            version: 1, segment_count: n, source: Field(&source),
            statement: Field(&statement), intermediate_roots: Roots(&roots),
        };
        let batch = norito::encode_canonical(&bound).unwrap();
        assert_eq!(batch.len(), norito::canonical_frame_len(&bound).unwrap());
        std::fs::write(out.join(format!("batch-{n}.bin")), &batch).unwrap();
        for i in 0..n {
            let segment = BoundSegmentContext {
                version: 1, segment_count: n, ordinal: i, batch_context: Bytes(&batch),
            };
            let data = norito::encode_canonical(&segment).unwrap();
            assert_eq!(data.len(), norito::canonical_frame_len(&segment).unwrap());
            std::fs::write(out.join(format!("segment-{n}-{i}.bin")), data).unwrap();
        }
    }
}
"""


def source() -> str:
    """Select the checked Rust wrapper types, field order and payload methods."""
    batch = (BACKEND / "compact_execution_effect_batch.rs").read_text()
    effects = (SRC / "gadgets/public_transfer_statement/execution_effect.rs").read_text()
    return "\n".join([
        PREFIX,
        section(effects, "pub struct SourceExecutionEffectStatement<'a>", "impl<'a> SourceExecution"),
        section(effects, "struct TransitionSequence<'a>", "/// Local materialization"),
        section(batch, "struct Field<'a, T>", "/// Actual complete-effect"),
        FIXTURE,
    ])


def compile_frames(work: Path, target: Path | None) -> None:
    """Encode and independently measure all eleven frames with the local Norito build."""
    (work / "src").mkdir(parents=True, exist_ok=True)
    manifest = work / "Cargo.toml"
    manifest.write_text(MANIFEST.replace("fastpq-norito-replay", "fastpq-effect-frame-replay")
                        % json.dumps(str(ROOT / "crates/norito")))
    (work / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
    (work / "src/main.rs").write_text(source())
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    env.setdefault("CARGO_BUILD_JOBS", "4")
    subprocess.run(["cargo", "run", "--offline", "--manifest-path", str(manifest),
                    "--target-dir", str(target or work / "target"), "--", str(work)],
                   cwd=ROOT, check=True, env=env, timeout=1200)


def replay(work: Path) -> None:
    """Check exact bytes for every ordinal using the model imported by the proof."""
    lean = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Fastpq.Security.EffectFrame"], cwd=lean,
                   check=True, timeout=1200)
    subprocess.run(["lake", "env", "lean", "--run", "tools/FastpqEffectFrameReplay.lean",
                    str(work)], cwd=lean, check=True, timeout=1200)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="iroha-effect-frame-") as path:
        compile_frames(Path(path), args.target_dir)
        replay(Path(path))
