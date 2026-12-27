#!/usr/bin/env python3
"""Compare compiled q77 column indexing, public phases and sparse SMT rows with Lean.

The temporary harness compiles the checkout's declarations with rustc. Rust
also checks periodicity across the complete 65,536-row physical trace. The sparse
constructor receives the same 32-bit statement words as the Lean runner.
"""
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

GADGET = "crates/fastpq_prover/src/gadgets/"
BLAKE = GADGET + "compact_blake2b_air.rs"
SMT = GADGET + "compact_smt_air.rs"
COLUMNS = "crates/fastpq_prover/src/backend/compact_public_columns.rs"
SMT_QUOTIENT = "crates/fastpq_prover/src/backend/compact_smt_quotient.rs"
HASH_PHASES = 512
SPARSE_ROWS = 704
SPARSE_WIDTH = 49
CANONICAL_STATEMENTS = 2
DIGEST_COUNT = 6


def declarations(path, needles):
    """Read the source declarations which own the public projection."""
    return "\n".join(rust_item(f"{path}::{needle}")[2] for needle in needles)


def statements():
    """Make two distinct checked statements and clear each required marker separately."""
    cases = []
    for seed, path in enumerate((0xa5a55a5a, 0x5a5aa5a5)):
        words = [path, path ^ 0xffffffff]
        for digest in range(DIGEST_COUNT):
            limbs = [0x80100000 * seed + 0x00100101 * digest + 0x00010101 * j
                     for j in range(8)]
            limbs[-1] |= 1 << 24
            words.extend(limbs)
        cases.append(words)
    for digest in range(DIGEST_COUNT):
        words = cases[0].copy()
        words[2 + 8 * digest + 7] &= ~(1 << 24)
        cases.append(words)
    return "".join(" ".join(map(str, words)) + "\n" for words in cases)


def smt_harness():
    """Extract the original ordered BTreeMap writes, including both leaf amendments."""
    constants = (
        "FIXED_COLUMN_COUNT", "FIXED_ROW_COUNT", "EXPORT_PHASE", "LAST_PHASE", "PORT_MASKS",
        "OLD_EXPORT", "NEW_EXPORT", "SIBLING_FREE", "UPDATE_RESET", "FINAL_ROW", "LEAF_ROWS",
        "OLD_ROOT_ROWS", "FINAL_EXPORT", "FIRST_ROW", "OLD_LEAVES", "NEW_LEAVES",
    )
    types = declarations(SMT, ("pub type DigestLimbs =", "pub const PHYSICAL_ROWS_PER_UPDATE:"))
    for needle in ("pub struct PublicUpdate {", "pub struct PublicStatement {"):
        types += "\n#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n" + declarations(SMT, (needle,))
    definitions = declarations(SMT_QUOTIENT, tuple(f"const {name}:" for name in constants) + (
        "fn port_mask(", "pub(super) struct CompactSmtFixedColumns {", "fn shape_error(",
    ))
    methods = declarations(SMT_QUOTIENT, (
        "pub(super) fn new(statement: &PublicStatement)", "pub(super) fn positions(&self)",
        "pub(super) fn rows(&self)",
    ))
    return (r"""
mod sparse {
use super::projection::{HASH_COUNT, PHYSICAL_HASH_ROWS, PHYSICAL_ROW_COUNT, UPDATE_COUNT};
use std::{collections::BTreeMap, io::{self, BufRead}};
#[derive(Debug)]
pub(super) enum Error { InvalidTraceShape { details: String } }
type Result<T> = std::result::Result<T, Error>;
""" + types + "\n" + definitions + "\nimpl CompactSmtFixedColumns {\n" + methods + r"""
}
pub(super) fn replay() {
    for (case, line) in io::stdin().lock().lines().enumerate() {
        let words: Vec<u32> = line.unwrap().split_whitespace().map(|w| w.parse().unwrap()).collect();
        assert_eq!(words.len(), 50);
        let digest = |d: usize| -> DigestLimbs { words[2+8*d..10+8*d].try_into().unwrap() };
        let statement = PublicStatement {
            old_root: digest(0), new_root: digest(1),
            updates: std::array::from_fn(|u| PublicUpdate {
                old_leaf: digest(2+2*u), new_leaf: digest(3+2*u), path: words[u],
            }),
        };
        match CompactSmtFixedColumns::new(&statement) {
            Ok(fixed) => {
                assert_eq!(fixed.statement, statement);
                println!("smt {case} accepted");
                assert_eq!(fixed.positions().len(), FIXED_ROW_COUNT);
                assert_eq!(fixed.rows().len(), FIXED_ROW_COUNT);
                for (address, cells) in fixed.positions().iter().zip(fixed.rows()) {
                    assert_eq!(cells.len(), FIXED_COLUMN_COUNT);
                    print!("{address}");
                    for cell in cells { print!(" {cell}"); }
                    println!();
                }
            }
            Err(Error::InvalidTraceShape { details }) => {
                assert_eq!(details, "compact SMT public digest marker is not canonical");
                println!("smt {case} rejected");
            }
        }
    }
}
}
""")


def harness():
    """Compile the checkout's constructors in a dependency-free native harness."""
    blake = declarations(BLAKE, ("pub const ROW_COUNT:", "pub const COLUMN_COUNT:"))
    shape = declarations(SMT, (
        "pub const UPDATE_COUNT:", "pub const PATH_LEVELS:", "pub const HASHES_PER_LEVEL:",
        "pub const HASH_COUNT:", "pub const PHYSICAL_HASH_ROWS:", "pub const PHYSICAL_ROW_COUNT:",
        "pub const COLUMN_COUNT:", "pub struct PhysicalRowIndex(",
    ))
    phase = declarations(SMT, ("pub const fn phase(self)",))
    projection = declarations(COLUMNS, (
        "const PUBLIC_COLUMN_COUNT:", "const COMMITTED_COLUMN_COUNT:", "const PUBLIC_COLUMNS:",
        "const COMMITTED_COLUMNS:", "const NODE_DOMAIN:", "const NODE_BYTES:", "const PRESENT_OFFSET:",
        "const LENGTH_OFFSET:", "const COUNT_OFFSET:", "const fn committed_columns()", "fn domain_limb(",
        "fn base_values(",
    ))
    return ("mod compact_blake2b_air {\n" + blake + "\n}\nmod projection {\n"
            + "use super::compact_blake2b_air::{self, ROW_COUNT as EXECUTING_ROWS};\n"
            + shape + "\nimpl PhysicalRowIndex {\n" + phase + "\n}\n" + projection + r"""
pub(super) fn replay() {
    fn emit<T: ToString>(values: &[T]) {
        println!("{}", values.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "));
    }
    emit(&PUBLIC_COLUMNS);
    emit(&COMMITTED_COLUMNS);
    let row = |i| base_values(PhysicalRowIndex(i));
    for i in 0..PHYSICAL_HASH_ROWS {
        emit(&row(i));
    }
    for i in PHYSICAL_HASH_ROWS..PHYSICAL_ROW_COUNT {
        assert_eq!(row(i), row(i % PHYSICAL_HASH_ROWS), "physical row {i}");
    }
}
}
""" + smt_harness() + "\nfn main() { projection::replay(); sparse::replay(); }\n")


def compare(lean, rust):
    """Require complete equality and diagnose the first differing row or column."""
    expected, actual = lean.splitlines(), rust.splitlines()
    cases = CANONICAL_STATEMENTS + DIGEST_COUNT
    total = 2 + HASH_PHASES + cases + CANONICAL_STATEMENTS * SPARSE_ROWS
    if len(actual) != total or len(expected) != total:
        raise ValueError(f"expected two index tables, 512 phases, {cases} SMT decisions and "
                         f"{CANONICAL_STATEMENTS} complete sparse tables; "
                         f"got Lean {len(expected)}, Rust {len(actual)} lines")
    offset = 2 + HASH_PHASES
    for i in range(offset):
        if expected[i] != actual[i]:
            name = ("public columns", "committed columns")[i] if i < 2 else f"phase {i-2}"
            raise ValueError(f"Lean and Rust differ on {name}")
    for case in range(cases):
        accepted = case < CANONICAL_STATEMENTS
        decision = f"smt {case} {'accepted' if accepted else 'rejected'}"
        if expected[offset] != decision or actual[offset] != decision:
            raise ValueError(f"SMT statement {case}: expected {decision!r}, "
                             f"got Lean {expected[offset]!r}, Rust {actual[offset]!r}")
        offset += 1
        if not accepted:
            continue
        previous = -1
        for row in range(SPARSE_ROWS):
            lean_cells = expected[offset].split()
            rust_cells = actual[offset].split()
            offset += 1
            if len(lean_cells) != SPARSE_WIDTH + 1 or len(rust_cells) != SPARSE_WIDTH + 1:
                raise ValueError(f"SMT statement {case} row {row}: expected an address and 49 cells")
            if lean_cells[0] != rust_cells[0]:
                raise ValueError(f"SMT statement {case} row {row}: address differs, "
                                 f"Lean {lean_cells[0]}, Rust {rust_cells[0]}")
            address = int(lean_cells[0])
            if not previous < address < 65536:
                raise ValueError(f"SMT statement {case} row {row}: invalid address order {address}")
            previous = address
            for col, (left, right) in enumerate(zip(lean_cells[1:], rust_cells[1:], strict=True)):
                if left != right:
                    raise ValueError(f"SMT statement {case} address {address} column {col}: "
                                     f"Lean {left}, Rust {right}")


def main():
    lean_dir = ROOT / "formal/lean"
    subprocess.run(["lake", "build", "Fastpq.PublicColumns", "Fastpq.SmtFixedRows"], cwd=lean_dir, check=True)
    with tempfile.TemporaryDirectory(prefix="fastpq-columns-") as directory:
        work = Path(directory)
        source = work / "replay.rs"
        executable = work / "replay"
        source.write_text(harness())
        subprocess.run(["rustc", "--edition=2024", str(source), "-o", str(executable)], cwd=ROOT, check=True)
        # Both runners can print the columns before reading any statements.
        # File-backed stdin avoids blocking both ends on full pipes.
        inputs = work / "statements.txt"
        inputs.write_text(statements(), encoding="ascii")
        with inputs.open("rb") as stream:
            rust = subprocess.check_output([executable], stdin=stream, text=True)
            stream.seek(0)
            lean = subprocess.check_output(
                ["lake", "env", "lean", "--run", "tools/FastpqPublicColumns.lean"],
                cwd=lean_dir, stdin=stream, text=True,
            )
    compare(lean, rust)
    print("Rust and Lean agree on both q77 index tables, all 512 public phases across 65,536 "
          "physical rows, all 704 × 49 sparse SMT cells for each of two statements, "
          "and all six rejected digest-marker controls.")


if __name__ == "__main__":
    main()
