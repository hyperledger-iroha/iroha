#!/usr/bin/env python3
"""Replay native AMX admission, reservation preflight and unsigned Prepare deferral against Lean."""
from pathlib import Path
import re
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

OWNER = "crates/irohad/src/amx_relay/pending_custody.rs"


def declaration(needle):
    return rust_item(f"{OWNER}::{needle}")[2]


def replace_once(source, before, after):
    if source.count(before) != 1:
        raise ValueError(f"expected one occurrence of {before!r} in Rust admission source")
    return source.replace(before, after)


def harness():
    group = declaration("pub(super) fn reserve_group(")
    exact = re.search(r"let exact_group = (match keys\s*\{.*?\n        \});\s*if !exact_group", group, re.S)
    dry_run = re.search(r"if\s+(keys\s*\.iter\(\)\s*\.any\(.*?\)\))\s*\{", group, re.S)
    if exact is None or dry_run is None:
        raise ValueError("could not isolate reserve_group's exact admission and dry run")
    return (r"""
use std::io::{self, BufRead};
type Digest32 = u64;
type Hash = u64;
type Result<T> = std::result::Result<T,CustodyError>;
enum CustodyError { Capacity }
mod relay {
use super::{Digest32,Hash,Result,CustodyError};
type TransactionIdentityV1 = u64;
#[allow(dead_code)]
""" + declaration("pub(super) enum Progress {") + r"""
#[derive(Clone,Debug,PartialEq,Eq)]
""" + declaration("pub(super) enum PendingKind {") + "\n#[derive(Clone,Debug,PartialEq,Eq)]\n"
            + declaration("pub(super) struct PendingKey {") + "\nimpl PendingKey {\n"
            + declaration("fn handoff_group(") + "\n" + declaration("pub(super) fn can_defer_unsigned_prepare(")
            + "}\n#[derive(Default)]\n" + declaration("struct Inventory {")
            + "\nimpl Inventory {\n" + declaration("fn admit(&mut self, key:") + r"""
}
fn key(i: usize) -> PendingKey {
    let (source_plan, instruction, kind) = if i < 3 {
        (i, 0, PendingKind::Carrier)
    } else {
        let g = (i - 3) / 2;
        let effect = (g % 2) as Hash;
        let kind = if i % 2 == 1 {PendingKind::HandoffCarrier(effect)} else {PendingKind::Handoff(effect)};
        (g / 4, (g / 2) % 2, kind)
    };
    PendingKey { source_plan: source_plan as Digest32, instruction: instruction as Hash, kind }
}
struct Visitor { maximum_pending: usize }
impl Visitor {
    fn refused(&self, inventory: &mut Inventory, keys: &[PendingKey]) -> bool {
""" + dry_run[1] + r"""
    }
}
fn exact(keys: &[PendingKey]) -> bool {
""" + exact[1] + r"""
}
pub(super) fn replay(input: &str) -> String {
    let w: Vec<usize> = input.split_whitespace().map(|s| s.parse().unwrap()).collect();
    let (mode, cap, count) = (w[0], w[1], w[2]);
    let inv = &w[3..3+count];
    let raw: Vec<_> = w[3+count..].iter().copied().map(key).collect();
    if mode == 1 && !exact(&raw) {return "binding".into()}
    let mut inventory = Inventory::default();
    for id in inv {
        if inventory.admit(&key(*id), cap).is_err() {return "snapshot".into()}
    }
    let refused = match mode {
        0 => inventory.admit(&raw[0],cap).is_err(),
        1 => Visitor {maximum_pending:cap}.refused(&mut inventory,&raw),
        2 => {
            let observed = match w[4+count] {
                0 => Progress::Reserved,
                1 => Progress::SignedCarrier { identity: 1 },
                2 => Progress::Carrier { identity: 1, target_height: 3 },
                3 => Progress::Handoff { inspected_height: 2, captured_tip: 3 },
                4 => Progress::LiveApproval,
                5 => Progress::ExpiredCarrier { identity: 1, expires_at_ms: 2 },
                _ => panic!("invalid progress"),
            };
            if raw[0].can_defer_unsigned_prepare(&observed) {
                inventory.pending.retain(|k| k != &raw[0]);
            }
            inventory.admit(&raw[2], cap).is_err()
        }
        _ => panic!("invalid replay mode"),
    };
    if refused {return "capacity".into()}
    let mut words = vec!["accepted".to_owned(),inventory.pending.len().to_string()];
    words.extend((0..19).filter(|&i| inventory.pending.contains(&key(i))).map(|i| i.to_string()));
    words.join(" ")
}
}
fn main() {
    for line in io::stdin().lock().lines() {println!("{}",relay::replay(&line.unwrap()));}
}
""")


def cases():
    snapshots = [(), (0,), (0, 1), (0, 0), (3,), (4,), (3, 4), (4, 3), (0, 3),
                 (0, 1, 4), (3, 3), (5,), (7,), (11,), (3, 6)]
    # Exercise all 8 source/instruction/effect triples in both member positions.
    raw = [(), (0,), (1,), (2,), (3,), (4,), (3, 4, 0), (0, 0)]
    raw.extend((i, j) for i in range(3, 19) for j in range(3, 19))
    for cap in range(4):
        for snapshot in snapshots:
            for i in range(19):
                yield (0, cap, len(snapshot), *snapshot, i)
            for request in raw:
                yield (1, cap, len(snapshot), *snapshot, *request)
    # Matched pre-sign refusal under the original lease. Check both the next
    # admission and all surviving keys, including partial and complete handoffs.
    for cap in (1, 2):
        for snapshot in [(0,), (0, 3, 4), (1, 3), (0, 1, 3, 4)]:
            if sum(key < 3 for key in snapshot) > cap:
                continue
            for target in snapshot:
                for progress in range(6):
                    for candidate in range(3):
                        yield (2, cap, len(snapshot), *snapshot, target, progress, candidate)


def compare(expected, actual, inputs):
    if len(expected) != len(inputs) or len(actual) != len(inputs):
        raise ValueError("replay output count differs from input count")
    for case, left, right in zip(inputs, expected, actual, strict=True):
        if left != right:
            raise ValueError(f"AMX reservation input {case}: Lean {left!r}, Rust {right!r}")


def main():
    lean_dir = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Amx.RelayReservation"], cwd=lean_dir, check=True)
    corpus = list(cases())
    data = "".join(" ".join(map(str, item)) + "\n" for item in corpus)
    lean = subprocess.check_output(["lake", "env", "lean", "--run", "tools/AmxReservationReplay.lean"],
                                   cwd=lean_dir, input=data, text=True).splitlines()
    original = harness()
    with tempfile.TemporaryDirectory(prefix="amx-admission-") as directory:
        path = Path(directory)
        source, binary = path / "replay.rs", path / "replay"

        def execute(text, flags=()):
            source.write_text(text, encoding="utf-8")
            subprocess.run(["rustc", "--edition=2024", *flags, str(source), "-o", str(binary)],
                           cwd=ROOT, check=True)
            return subprocess.check_output([binary], input=data, text=True).splitlines()

        compare(lean, execute(original), corpus)
        # Compile source-local controls only in the disposable harness. HC490 is
        # the actual native test mutation for a handoff behind a full ordinary pool.
        controls = {
            "HC490": (original, ("--cfg", "test", "--cfg", 'sumeragi_daemon_mutation="HC490"')),
            "repeat key": (replace_once(original, "self.pending.contains(key)", "false"), ()),
            "handoff group": (replace_once(original, "existing != group", "false"), ()),
            "plan match": (replace_once(original, " && carrier.source_plan == handoff.source_plan", ""), ()),
            "instruction match": (replace_once(original, "&& carrier.instruction == handoff.instruction", ""), ()),
            "effect match": (replace_once(original, "first == second && ", ""), ()),
            "member order": (replace_once(original, "(&carrier.kind, &handoff.kind)",
                                          "(&handoff.kind, &carrier.kind)"), ()),
            "defer handoff": (replace_once(original, "matches!(self.kind, PendingKind::Carrier) && ", ""), ()),
            "defer signed": (replace_once(original, " && matches!(progress, Progress::Reserved)", ""), ()),
        }
        for name, (text, flags) in controls.items():
            actual = execute(text, (*flags, "-A", "unused_variables"))
            if len(actual) != len(lean) or actual == lean:
                raise ValueError(f"invalid or undetected AMX admission control: {name}")
    print(f"Rust and Lean agree on {len(corpus)} AMX inventory, batch and deferral cases; "
          f"all {len(controls)} admission mutations were detected.")


if __name__ == "__main__":
    main()
