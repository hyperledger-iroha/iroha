#!/usr/bin/env python3
"""Compare activate_due's compiled Rust worklist with Lean on the same World rows."""
from pathlib import Path
import re
import subprocess
import tempfile

from parliament_worklist_refinement import ROOT, sources
from sumeragi_rust_source import _scope, _source_code

MAX_HEIGHT = (1 << 64) - 1
# Keep the shared prefix and late differing bytes to exercise the full 32-byte order.
IDENTITIES = tuple(bytes.fromhex(value) for value in (
    "00" * 32, "00" * 31 + "01", "00" * 30 + "0100", "01" + "00" * 31,
    "01" + "00" * 30 + "01", "7f" + "ff" * 31, "80" + "00" * 31, "ff" * 32,
))
STATUSES = ("Scheduled", "Activated", "Lapsed", "Cancelled")

# Only the published World inputs, Rust codec/schema derives and reader plumbing are
# supplied by the harness. The ChangeSetId field and its ordering derives come from
# the real declaration. Rust's BTreeMap enumerates unique map keys in native order.
RUST = '''
use std::collections::BTreeMap;
macro_rules! identity {
    (#[derive($clone:ident, $copy:ident, $debug:ident, $peq:ident, $eq:ident,
              $pord:ident, $ord:ident, $hash:ident, Encode, Decode,
              iroha_schema::IntoSchema, norito::NoritoSchema,)]
     #[norito_schema(name = "iroha_data_model::runtime::lifecycle::ChangeSetId")]
     pub struct ChangeSetId(pub $bytes:ty);) => {
        #[derive($clone, $copy, $debug, $peq, $eq, $pord, $ord, $hash)]
        pub struct ChangeSetId(pub $bytes);
    }
}
identity! { IDENTITY_DECLARATION }
#[derive(PartialEq)]
enum ChangeSetStatusV1 { Scheduled, Activated(u64), Lapsed(u64), Cancelled(u64) }
struct Change { effective_height: u64 }
struct Record { status: ChangeSetStatusV1, change_set: Change }
struct World { runtime_change_sets: BTreeMap<ChangeSetId, Record> }
fn selected(wtx: &World, height: u64) -> Vec<(u64, ChangeSetId)> {
    PRODUCTION_WORKLIST
    due
}
fn replay(index: usize, height: u64, rows: Vec<(ChangeSetId, u64, ChangeSetStatusV1)>) {
    let wtx = World { runtime_change_sets: rows.into_iter().map(|(id, effective_height, status)|
        (id, Record { status, change_set: Change { effective_height } })).collect() };
    print!("{index}");
    for (effective, id) in selected(&wtx, height) {
        print!(" {effective}:");
        for byte in id.0 { print!("{byte:02x}"); }
    }
    println!();
}
fn main() { RUN_CASES }
'''

LEAN = '''import ParliamentUpgrade.WorklistSource

open ParliamentUpgrade Iroha.Isi.Runtime.ChangeSets

-- Worklist selection reads only the map key, effective height and status.
private def record (id effective : Nat) (status : Status) : Record := {
  changeSet := {
    id, network := 1, root := .universal, effective, predecessor := 2, successor := 3
    disables := false, spartan := false, named := [], wires := [] }
  status
  proposedMs := 0
  approvedHeight := 0
  approvedMs := 0
  notice := ⟨0, 0, 0⟩
  window := 1
  attestations := [] }

private def emitWorklist (index height : Nat) (table : Worklist.Table) : IO Unit := do
  let items := (Worklist.keys height table).map fun (effective, key) => s!"{effective}:{key}"
  IO.println (String.intercalate " " (toString index :: items))
'''


def cases():
    """Return (block height, World rows) with all statuses and equality boundaries."""
    patterns = (
        [],
        [(7, 0, 0), (4, 1, 0), (2, MAX_HEIGHT, 0), (0, 0, 1)],
        [(i, 7, 0) for i in reversed(range(len(IDENTITIES)))],
        [(i, (8, 7, 1, 9, 7, MAX_HEIGHT, 0, 7)[i], i % 4) for i in range(8)],
        [(i, (MAX_HEIGHT, 3, MAX_HEIGHT - 1, 7, MAX_HEIGHT, 1, 7, 0)[i], 0) for i in range(8)],
        [(i, i, 1 + i % 3) for i in range(8)],
    )
    return [(height, [(IDENTITIES[i], effective, STATUSES[status]) for i, effective, status in rows])
            for rows in patterns for height in (0, 6, 7, 8, MAX_HEIGHT - 1, MAX_HEIGHT)]


def worklist_fragment(method):
    """Extract the complete worklist prefix from the unique top-level activate_due owner."""
    code = _source_code(method)
    start = list(re.finditer(r"\blet\s+mut\s+due\s*:", code))
    end = list(re.finditer(r"\blet\s+catalog\s*=", code))
    if len(start) != 1 or len(end) != 1 or end[0].start() <= start[0].start():
        raise ValueError("activate_due worklist boundaries changed")
    for boundary in (start[0], end[0]):
        groups, _ = _scope(code, boundary.start())
        if len(groups) != 1 or groups[0][0] != "{":
            raise ValueError("activate_due worklist must be in the outer function body")
    return method[start[0].start():end[0].start()]


def rust_calls(inputs):
    calls = []
    for index, (height, rows) in enumerate(inputs):
        entries = []
        for raw, effective, status in rows:
            value = status if status == "Scheduled" else status + "(5)"
            entries.append(f"(ChangeSetId({list(raw)}), {effective}, ChangeSetStatusV1::{value})")
        calls.append(f"replay({index}, {height}, vec![{', '.join(entries)}]);")
    return "\n".join(calls)


def lean_program(inputs):
    calls = []
    for index, (height, rows) in enumerate(inputs):
        entries = []
        for raw, effective, status in sorted(rows):
            value = ".scheduled" if status == "Scheduled" else f"(.{status.lower()} 5)"
            key = int.from_bytes(raw, "big")
            entries.append(f"({key}, record {key} {effective} {value})")
        calls.append(f"#eval emitWorklist {index} {height} [{', '.join(entries)}]")
    return LEAN + "\n".join(calls) + "\n"


def rust_results(inputs, lines):
    if len(lines) != len(inputs):
        raise ValueError("Rust replay omitted worklist results")
    results = []
    for index, line in enumerate(lines):
        number, *items = line.split()
        if number != str(index):
            raise ValueError(f"Rust replay case out of sequence: {line}")
        keys = [number]
        for item in items:
            effective, raw = item.split(":")
            if not re.fullmatch(r"[0-9a-f]{64}", raw) or not effective.isdecimal():
                raise ValueError(f"unexpected Rust tuple {item}")
            keys.append(f"{effective}:{int(raw, 16)}")
        results.append(" ".join(keys))
    return results


def replay():
    items = sources()
    fragment = worklist_fragment(items["activate"])
    inputs = cases()
    program = RUST.replace("IDENTITY_DECLARATION", items["identity"]).replace("PRODUCTION_WORKLIST", fragment)
    with tempfile.TemporaryDirectory(prefix="parliament-worklist-") as directory:
        folder = Path(directory)
        binary = folder / "worklist"
        subprocess.run(["rustc", "--edition=2024", "-o", str(binary), "-"], cwd=ROOT,
                       input=program.replace("RUN_CASES", rust_calls(inputs)), text=True, check=True)
        results = rust_results(inputs, subprocess.check_output([str(binary)], text=True).splitlines())
        model = folder / "WorklistReplay.lean"
        model.write_text(lean_program(inputs))
        subprocess.run(["lake", "build", "ParliamentUpgrade.WorklistSource"], cwd=ROOT / "formal/lean", check=True)
        lean = subprocess.check_output(["lake", "env", "lean", str(model)],
                                       cwd=ROOT / "formal/lean", text=True).splitlines()
        if len(lean) != len(inputs):
            raise ValueError(f"expected {len(inputs)} Lean worklists, got {len(lean)}")
        for native, expected in zip(results, lean, strict=True):
            if native != expected:
                raise ValueError(f"Rust worklist differs from Lean: Rust {native}, Lean {expected}")
    return len(inputs)


if __name__ == "__main__":
    print(f"Compiled Rust and Lean agree on {replay()} ordered worklists.")
