#!/usr/bin/env python3
"""Extract the committed replay view and carrier visitor for FastpqLedgerSource.

Run --check to compare source bodies with the Lean grammar. --compare also
builds the Rust replay harness and checks each proposed publication. The
logical reader supplies BTreeMap::get, and get_each as that lookup of every
key in input order. The fixture supplies the pre-block reveal verdict. Neither exercise qualifies disk storage or verifier codegen.
"""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import Optional

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "crates/iroha_core/src"
LEAN = ROOT / "formal/lean/tools/FastpqLedgerSource.lean"
TX = CORE / "tx.rs"
STORAGE = CORE / "state/storage_transactions.rs"
BLOCK = CORE / "block.rs"
VISITOR = "for_each_canonical_carrier_membership_hash"
READ = "membership_at_cut"


def function(path: Path, name: str) -> str:
    """Read a complete ordinary Rust item with nested blocks in this subset."""
    source = path.read_text()
    matches = list(re.finditer(rf"\bfn {name}\b[^{{;]*\{{", source))
    if len(matches) != 1:
        raise ValueError(f"expected one {name}")
    start = matches[0].start()
    depth = 1
    for end in range(matches[0].end(), len(source)):
        depth += (source[end] == "{") - (source[end] == "}")
        if not depth:
            return source[start:end+1]
    raise ValueError(f"unclosed {name}")


def body(path: Path, name: str) -> str:
    return function(path, name).split("{", 1)[1][:-1]


def grammar(text: str) -> str:
    """Preserve Rust tokens, spacing out question marks and field selectors."""
    if re.search(r"[^a-zA-Z0-9_ +!=.?:\n*;|{},&()<>]", text):
        raise ValueError("unsupported input to ledger grammar")
    return re.sub(r"(?<=[\w)])([.?])", r" \1", text.rstrip())


def extracted() -> str:
    lookup = grammar(body(STORAGE, READ))
    visit = grammar(body(TX, VISITOR))
    return f"""def {READ} (latest : Option Tip) (history : List (Hash × UInt64))
    (undo_latest : Bool) (key : Hash) : Option UInt64 := cut!{{{lookup}
}}

def {VISITOR}
    (world : UInt64 → Carrier → Option Hash) (height : UInt64) (entrypoints : List Carrier)
    (visit : List Hash → Hash → Option Hash → List Hash) : List Hash := visitor!{{{visit}
}}"""


def check(text: str) -> None:
    start, stop = "-- BEGIN ledger-source\n", "\n-- END ledger-source"
    if text.count(start) != 1 or text.count(stop) != 1:
        raise ValueError("missing or duplicate ledger source block")
    if text.split(start)[1].split(stop)[0] != extracted():
        raise ValueError("Rust membership or visitor body differs from FastpqLedgerSource")


# Each projected input is (kind, carrier seed, payload seed). An absent
# envelope seed in a reveal means its outer key equals the signed identity.
Entry = tuple[str, Optional[int], int]
Action = tuple[int, bool, list[Entry]]


def fixtures() -> list[Action]:
    genesis = [("commit", 9, 0), ("sig", None, 127)]
    second = [
        ("reveal", 7, 128),
        ("ballot", 17, 0),
        ("unauthorized", 5, 3),
        ("commit", 7, 0),
        ("reveal", None, 4),
        ("sig", None, 0),
    ]
    return [
        (0, False, []),
        (1, True, []),
        (1, False, genesis),
        (1, False, genesis[::-1]),
        (3, False, []),
        (2, False, second),
        (2, False, second[::-1]),
        (3, False, [("sig", None, 128)]),
        (3, False, [("unauthorized", 41, 127)]),
        (2, True, [("commit", 9, 0)]),
        (3, False, [("commit", 5, 0)]),
        (2, True, [("sig", None, 4), ("sig", None, 0)]),
        (3, False, [("sig", None, 128), ("sig", None, 3), ("commit", 17, 0)]),
        (4, False, [("sig", None, 4)]),
        (4, False, [("reveal", 9, 12)]),
        (3, True, [("unauthorized", 5, 3), ("ballot", 17, 0)]),
        (4, False, [("sig", None, 3), ("sig", None, 128)]),
        (4, True, []),
        (5, False, [("sig", None, 128)]),
        (6, False, [("reveal", 13, 255)]),
        (6, True, [("reveal", 13, 127)]),
    ]


def project(entry: Entry) -> tuple[str, str]:
    """Produce identical projected data in the Rust and Lean fixture languages."""
    kind, key, seed = entry
    p, q = f"payload({seed})", f"(payload {seed})"
    if kind == "sig":
        return f"External({p})", f".external {q}"
    if key is None:
        k, h = f"{p}.try_hash_as_entrypoint().unwrap()", f"(signed {q})"
    else:
        k, h = f"[{key};32]", f"(Vector.replicate 32 {key})"
    if kind == "commit":
        return f"SealedCommitment({k})", f".commitment {h}"
    if kind == "ballot":
        return f"AnonymousBallot({k})", f".ballot {h}"
    if kind not in ("reveal", "unauthorized"):
        raise ValueError("unexpected carrier")
    auth = str(kind == "reveal").lower()
    return (
        f"SealedReveal(Reveal{{envelope:{k},intent:{p},authorized:{auth}}})",
        f".reveal {h} {q} {auth}",
    )


def scenarios(actions: list[Action]) -> tuple[str, str]:
    entries = [entry for _, _, xs in actions for entry in xs]
    keys = sorted({255, *(k for _, k, _ in entries if k is not None)})
    signed = sorted({s for t, _, s in entries if t not in ("commit", "ballot")})
    rust_probes = [f"[{k};32]" for k in keys]
    rust_probes += [f"payload({n}).try_hash_as_entrypoint().unwrap()" for n in signed]
    lean_probes = [f"Vector.replicate 32 {k}" for k in keys]
    lean_probes += [f"signed (payload {n})" for n in signed]
    rust = ["let probes = [" + ",".join(rust_probes) + "];"]
    lean = ["def probes : List Hash := [" + ",".join(lean_probes) + "]"]
    lean.append("def actions : List Action := [")
    cases = []
    for n, undo, inputs in actions:
        flag = str(undo).lower()
        rs = ",".join(project(e)[0] for e in inputs)
        ls = ",".join(project(e)[1] for e in inputs)
        rust.append(f"trace(&mut s, {n}, {flag}, Block(vec![{rs}]), &probes);")
        cases.append(f"⟨{flag}, {n}, ⟨Vector.replicate 32 {101 + 2*len(cases)}, [{ls}]⟩⟩")
    lean.append(",\n".join(cases) + "]")
    return "\n".join(rust), "\n".join(lean)


def rust_driver(cases: str) -> str:
    """Exercise the exact source, with projected data replacing typed calls."""
    staging = body(STORAGE, "tip_from_sources")
    start = staging.index("let sorted = keys.as_mut_slice();")
    end = staging.index("keys.truncate(unique);") + len("keys.truncate(unique);")
    publish = body(STORAGE, "admit_publication")
    publish = publish[publish.index("let previous_height ="):]
    checks = body(BLOCK, "validate_static_with_snapshot")
    tests = re.findall(
        r"if (committed_(?:carrier_heights\.iter\(\)\.any|height\s*\.as_ref)\b[^;]*?) \{\s*"
        r"return Err\(BlockValidationError::HasCommittedTransactions\);",
        checks, re.S,
    )
    if len(tests) != 2:
        raise ValueError("missing committed transaction guard")
    shell = LEAN.with_name("FastpqLedgerReplay.rs").read_text()
    replacements = {
        "// @outer": body(TX, "carrier_outer_identity"),
        "// @visitor": body(TX, VISITOR),
        "// @membership": function(STORAGE, READ),
        "// @publication": publish,
        "// @vectors": body(BLOCK, "committed_transaction_heights"),
        "// @sort": staging[start:end],
        "CARRIER_TEST": tests[0],
        "SIGNED_TEST": tests[1],
        "// @fixtures": cases,
    }
    for marker, value in replacements.items():
        if shell.count(marker) != 1:
            raise ValueError(f"missing or duplicate template marker {marker}")
        shell = shell.replace(marker, value)
    return shell


def lean_driver(cases: str) -> str:
    return """import FastpqLedgerSource
open Fastpq.Security
open LedgerHistory
open LedgerReplay (Action State)
open SourceAdmission (Hash)
def payload (n : UInt8) := List.replicate n.toNat n
""" + cases + """
def heights (rows : List (Option UInt64)) :=
  String.intercalate "," (rows.map fun h => toString (h.getD 0))
def traceOne (s : State) (a : Action) : IO State := do
  let ks := LedgerSource.stagedKeys a.height a.block
  let full := String.intercalate "," (ks.map fun k => PaymentDigest.hex k.toList)
  let hs := BlockReader.vectors (LedgerSource.read s.2 false) (a.block.entries.map row)
  let ok := LedgerSource.before s a
  let commit := publish s.2 a.replace ⟨a.height,ks⟩
  let result := LedgerSource.run s a
  let nextState := result.getD s
  let probe := fun undo => heights (probes.map (LedgerSource.read nextState.2 undo))
  IO.println (String.intercalate "|" [full,heights hs.1,heights hs.2,toString ok,
    toString commit.isSome,toString result.isSome,probe false,probe true])
  return nextState
#eval (do
  let _ ← actions.foldlM traceOne ([],index [])
  pure () : IO Unit)
"""


def compare(deps: Path) -> int:
    libs = list(deps.glob("libiroha_crypto-*.rlib"))
    if len(libs) != 1:
        raise ValueError("pass --deps pointing at the pinned target's unique iroha_crypto rlib")
    cases = fixtures()
    rs, ls = scenarios(cases)
    with tempfile.TemporaryDirectory(prefix="fastpq-ledger-") as d:
        rust = Path(d) / "Ledger.rs"
        lean = Path(d) / "Ledger.lean"
        driver = Path(d) / "ledger"
        rust.write_text(rust_driver(rs))
        lean.write_text(lean_driver(ls))
        subprocess.run([
            "rustc", "--edition", "2024", "-Dwarnings", "-L", f"dependency={deps}",
            "--extern", f"iroha_crypto={libs[0]}", rust, "-o", driver,
        ], check=True)
        native = subprocess.check_output([driver], text=True).splitlines()
        reference = subprocess.run(["lean", "-j1", lean], text=True, stdout=subprocess.PIPE)
        if reference.returncode:
            raise ValueError(reference.stdout[:1800])
        evaluated = reference.stdout.splitlines()
        if len(native) != len(cases) or len(evaluated) != len(cases):
            raise ValueError("missing projected block trace")
        for i, (left, right) in enumerate(zip(native, evaluated, strict=True)):
            if left != right:
                raise ValueError(f"ledger replay row {i}: Rust {left}, Lean {right}")
    return len(cases)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify the two embedded bodies")
    parser.add_argument("--compare", action="store_true", help="replay with Lean on LEAN_PATH")
    parser.add_argument("--deps", type=Path, default=Path(os.getenv("CARGO_TARGET_DIR", "target"))
                        / "debug/deps")
    args = parser.parse_args()
    check(LEAN.read_text())
    print("Checked the Rust membership and carrier visitor bodies")
    if args.compare:
        print(f"Compared {compare(args.deps)} staged publication traces")


if __name__ == "__main__":
    main()
