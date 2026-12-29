"""Optional replay of the source-derived strict key guard on both Rust suites.

Run python3 -B -m pytest -q -s pytests/scripts/fastpq_strict_replay_test.py
after compiling FastpqStrictSource.lean. Put lean on PATH and its compiled
dependencies on LEAN_PATH. CARGO_TARGET_DIR selects the debug Rust build.
The same FASTPQ_*_RLIB paths as the two underlying suites are supported.
"""

import os
from pathlib import Path
import shutil
import struct
import subprocess

import pytest

from pytests.scripts import fastpq_signature_input_test as signature
from pytests.scripts import fastpq_strict_field_test as field
from pytests.scripts.fastpq_payload_wire_test import samples  # noqa: F401


LEAN_PATH = os.environ.get("LEAN_PATH", "").split(os.pathsep)
pytestmark = pytest.mark.skipif(
    struct.calcsize("P") != 8 or not shutil.which("lean") or not shutil.which("rustc")
    or not any((Path(p) / "FastpqStrictSource.olean").is_file() for p in LEAN_PATH if p),
    reason="requires 64-bit Rust and a matching lean and LEAN_PATH with FastpqStrictSource",
)

# Keep each original oracle unchanged. These two projections differ from the
# earlier replays only in their choice of the source-level implementation.
DRIVER = r"""
import FastpqStrictSource
open Fastpq.Security
open FiatPoint

def showLimbs (x : StrictField.Limbs) : Option String := do
  let bs ← FiatOutput.to_bytes x
  return String.intercalate "," ([x.a,x.b,x.c,x.d,x.e].map toString) ++ ":" ++ SignatureInput.hex bs

def fieldRow (line : String) : Option String := do
  let [k,l,r] := line.splitOn "\t" | none
  let key ← SignatureInput.parse k.toList
  let x ← StrictField.withLimbs (← (l.splitOn ",").mapM String.toNat?)
  let y ← StrictField.withLimbs (← (r.splitOn ",").mapM String.toNat?)
  guard (key.length = 32)
  let a := StrictField.triple x.raw
  let b := StrictField.triple y.raw
  let out := [toString (StrictSource.strict key),toString (equal x y),toString (equal x StrictField.zeroF)]
  let data := [← FiatSource.from_bytes (fun i => key[i.val]!),x.raw,y.raw,
    (add x y).raw,(sub x y).raw,(neg x).raw,
    ← FiatSource.carry a,← FiatSource.carry_mul a b,← FiatSource.carry_square a]
  return String.intercalate "\t" (out ++ (← data.mapM showLimbs) ++ [SignatureInput.hex (bytes (StrictSource.pow_p58 x))])

open SignatureInput (parse hex transcript)
open SourceAdmission (Hash)
def signatureRow (line : String) : Option String := do
  let [k,m,s] := line.splitOn "\t" | none
  let key ← parse k.toList
  let msg ← parse m.toList
  let sig ← parse s.toList
  if h : msg.length = 32 then
    let hash : Hash := ⟨msg.toArray,by simp [h]⟩
    let sha := if key.length = 32 ∧ sig.length = 64 then
      hex (SignatureInput.Sha.digest (transcript key hash (sig.take 32))) else "-"
    return String.intercalate "\t" [toString (StrictSource.strict key),
      toString (StrictSource.decodeEd key == some key),sha,toString (StrictSource.verifyEd key hash sig)]
  else none

def runRows (project : String → Option String) : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_REPLAY_INPUT" | throw (IO.userError "missing input")
  let data ← IO.FS.readFile path
  for s in data.splitOn "\n" do
    if !s.isEmpty then IO.println ((project s).getD "reject")
"""


def project(directory, lines, name):
    """Run one source projection. The imported digest tool already defines main."""
    path = directory / "Replay.lean"
    path.write_text(DRIVER + f"\n#eval runRows {name}\n")
    inputs = directory / "replay.tsv"
    inputs.write_text(lines)
    result = subprocess.run(
        ["lean", "-j1", path], capture_output=True, text=True, timeout=1200,
        env={**os.environ, "FASTPQ_REPLAY_INPUT": str(inputs.resolve())},
    )
    assert result.returncode == 0, result.stdout + result.stderr
    return result.stdout.splitlines()


def test_source_field(tmp_path):
    oracle = field.build_oracle(tmp_path)
    rows = list(field.vectors())
    lines = "".join(
        f"{k.hex()}\t{','.join(map(str, x))}\t{','.join(map(str, y))}\n"
        for k, x, y in rows
    )
    rust = subprocess.check_output([oracle], input=lines, text=True, timeout=120).splitlines()
    assert len(rust) == len(rows) and {s.split("\t")[0] for s in rust} == {"true", "false"}
    assert project(tmp_path, lines, "fieldRow") == rust
    print(f"{len(rows)} source-level strict key and field comparisons")


def test_source_signature(samples, tmp_path, monkeypatch):
    # Reuse the exact signed transaction fixtures, challenge digests, byte
    # transcript checks and verdicts. Only the Lean call under test changes.
    monkeypatch.setattr(signature, "replay", lambda tmp, rows: project(tmp, rows, "signatureRow"))
    signature.test_signature_input(samples, tmp_path)
