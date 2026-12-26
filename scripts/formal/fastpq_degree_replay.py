#!/usr/bin/env python3
"""Replay the current Rust compact hash compiler's degree vectors in Lean.

Compile the checkout's actual Blake2b equations, symbolic interner, ledger
compiler and checked degree interpreters with rustc. Compare the honest mask,
arbitrary low-degree candidate and private next-row gradings independently.
Only the public compilation output is recorded, in a temporary directory.
"""
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

SRC = "crates/fastpq_prover/src/"
BACK = SRC + "backend/"
HASH = BACK + "compact_hash_quotient.rs"
DEGREE = BACK + "air_degree.rs"
GADGET = SRC + "gadgets/compact_blake2b_air.rs"


def items(path, *needles):
    """Include each original declaration and its derive attributes."""
    lines = (ROOT / path).read_text().splitlines()
    result = []
    for needle in needles:
        _, start, source = rust_item(f"{path}::{needle}")
        if start >= 2 and lines[start - 2].startswith("#[derive("):
            result.append(lines[start - 2])
        result.append(source)
    return "\n".join(result)


def harness():
    field = items(SRC + "field.rs", "const GOLDILOCKS_MODULUS_V1:", "const EPSILON_V1:",
                  "fn add_base(left:", "fn sub_base(left:", "fn mul_base(left:",
                  "fn add_canonical(", "fn sub_canonical(", "fn reduce_base(", "fn reduce_wide(")
    gadget = items(GADGET, "const ROW_COUNT:", "const COLUMN_COUNT:", "const PARAMETER_WORD:",
                   "const REGISTERS:", "const SIGMA:", "struct RowIndex(", "impl RowIndex {",
                   "struct CompactRow<F", "fn fused_schedule(", "fn pack<F:", "fn packed_half<",
                   "fn fixed_limb<", "fn xor_bits<", "fn local_residues<", "fn push_import_residues<",
                   "fn push_fused_residues<", "fn transition_residues<")
    ledger = items(HASH, "const PERIOD:", "const LOCAL_SLOTS:", "const TRANSITION_SLOTS:",
                   "const INPUT_CELLS:", "struct HashNumerators<", "struct PhaseSet(",
                   "impl PhaseSet {", "struct PhaseMask {", "impl PhaseMask {", "struct Term {",
                   "struct CompiledLedger {", "fn group_phase<")
    ledger_impl = items(HASH, "fn compile()", "fn numerator_degree_bounds(")
    projection = items(BACK + "compact_public_columns.rs", "const PUBLIC_COLUMN_COUNT:",
                       "const PUBLIC_COLUMNS:", "const PUBLIC_POLYNOMIAL_DEGREE:")
    schedule = items("crates/fastpq_isi/src/compact_challenge.rs",
                     "const QUERY_COUNT:", "const TRACE_MASK_COEFFICIENTS:")
    expr = (ROOT / (BACK + "air_expression.rs")).read_text()
    return "\n".join((
        "#![allow(dead_code)]", "mod field {", field, "}",
        "mod gadgets { pub mod transfer_integer_air {",
        items(SRC + "gadgets/transfer_integer_air.rs", "pub trait IntegerAirField:"), "}}",
        "mod hash { use crate::gadgets::transfer_integer_air::IntegerAirField;",
        items(SRC + "gadgets/blake2b_compression_air.rs", "const INITIALIZATION_VECTOR:"),
        gadget, "}", "mod backend {",
        "use crate::{hash, gadgets::transfer_integer_air::IntegerAirField};",
        "use hash::{CompactRow, COLUMN_COUNT as HASH_COLUMNS};",
        items(SRC + "backend.rs", "fn add_mod(a:", "fn sub_mod(a:", "fn mul_mod(a:"),
        "mod air_expression {", expr, "}",
        "use air_expression::{Node, Expression, Builder}; use std::{cell::RefCell, collections::BTreeMap};",
        items(SRC + "gadgets/compact_trace_columns.rs", "fn hash_row_from_cells<", "fn hash_row_cells<"),
        "#[derive(Debug)] pub(super) enum Error { InvalidTraceShape { details: String } }",
        "type Result<T> = std::result::Result<T, Error>;",
        "mod air_degree { use super::{Node, Error, Result};",
        items(DEGREE, "struct PolynomialDegree(", "impl PolynomialDegree {", "fn evaluate_node_degrees(",
              "fn overflow()", "fn invalid(details:"), "}", "use air_degree::{PolynomialDegree, evaluate_node_degrees};",
        items(SRC + "gadgets/compact_smt_air.rs", "const UPDATE_COUNT:", "const PATH_LEVELS:",
              "const HASHES_PER_LEVEL:", "const HASH_COUNT:", "const PHYSICAL_HASH_ROWS:",
              "const PHYSICAL_ROW_COUNT:"),
        projection, schedule, items(BACK + "deep_geometry.rs", "const TRACE_ROWS:"),
        ledger, "impl CompiledLedger {", ledger_impl, "}",
        "struct HashPlan<'a> { compiled: &'a CompiledLedger, trace_rows: usize }",
        "impl HashPlan<'_> {", items(HASH, "pub(super) fn numerator_degree_bounds("), "}",
        EXPORT, "}", "fn main() { backend::export(); }",
    ))


EXPORT = r"""
pub(super) fn export() {
    let ledger = CompiledLedger::compile();
    let mask = PolynomialDegree::from_inclusive(TRACE_ROWS - TRACE_ROWS / PERIOD).unwrap();
    let columns = core::array::from_fn(|column| {
        PolynomialDegree::from_exclusive(if PUBLIC_COLUMNS.contains(&column) {
            PUBLIC_POLYNOMIAL_DEGREE + 1
        } else {
            TRACE_ROWS + TRACE_MASK_COEFFICIENTS
        })
    });
    let inputs: [_; INPUT_CELLS] = core::array::from_fn(|i| columns[i % hash::COLUMN_COUNT]);
    let widths = evaluate_node_degrees(&ledger.nodes, &inputs).unwrap();
    let slots = HashPlan { compiled: &ledger, trace_rows: TRACE_ROWS }.numerator_degree_bounds(&columns).unwrap();
    let slot_widths = slots.local.into_iter().chain(slots.transitions);
    let candidates: [_; INPUT_CELLS] = core::array::from_fn(|i| {
        PolynomialDegree::from_exclusive(if PUBLIC_COLUMNS.contains(&(i % hash::COLUMN_COUNT)) {
            PUBLIC_POLYNOMIAL_DEGREE + 1
        } else { 2 * TRACE_ROWS })
    });
    let private_next: [_; INPUT_CELLS] = core::array::from_fn(|i| {
        let private = i >= hash::COLUMN_COUNT && !PUBLIC_COLUMNS.contains(&(i - hash::COLUMN_COUNT));
        PolynomialDegree::from_exclusive(if private { 2 } else { 1 })
    });
    let candidate_regs = evaluate_node_degrees(&ledger.nodes, &candidates).unwrap();
    let next_regs = evaluate_node_degrees(&ledger.nodes, &private_next).unwrap();
    let candidate = ledger.numerator_degree_bounds(&candidates, mask).unwrap();
    let next = ledger.numerator_degree_bounds(&private_next, PolynomialDegree::from_exclusive(1)).unwrap();
    let candidate_slots = candidate.local.into_iter().chain(candidate.transitions);
    let next_slots = next.local.into_iter().chain(next.transitions);
    println!("{} {} {} {} {} {} {}", ledger.nodes.len(), ledger.masks.len(),
             LOCAL_SLOTS, TRANSITION_SLOTS, mask.exclusive(), ledger.max_degree, usize::MAX);
    // compile() keeps only the maximum. Recover each original interner entry by
    // invoking its own intern() on the emitted unique nodes in their original order.
    let mut builder = Builder::default();
    for (i, (&node, width)) in ledger.nodes.iter().zip(widths).enumerate() {
        assert_eq!(builder.intern(node), i);
        let (op, a, b) = match node {
            Node::Constant(v) => ("c", v, 0),
            Node::Input(j) => ("i", j as u64, 0),
            Node::Add(j,k) => ("+", j as u64, k as u64),
            Node::Sub(j,k) => ("-", j as u64, k as u64),
            Node::Mul(j,k) => ("*", j as u64, k as u64),
        };
        println!("{op} {a} {b} {} {} {} {}", builder.degrees[i], width.exclusive(),
                 candidate_regs[i].exclusive(), next_regs[i].exclusive());
    }
    assert_eq!(builder.degrees.into_iter().max().unwrap_or(0), ledger.max_degree);
    let grades = slot_widths.zip(candidate_slots).zip(next_slots);
    for (terms, ((width, candidate), next)) in ledger.local.iter().chain(&ledger.transitions).zip(grades) {
        print!("{} {} {} {}", width.exclusive(), candidate.exclusive(), next.exclusive(), terms.len());
        for t in terms { print!(" {} {}", t.expression, t.mask); }
        println!();
    }
}
"""


def main():
    lean = ROOT / "formal/lean"
    with tempfile.TemporaryDirectory(prefix="fastpq-hash-degrees-") as temp:
        directory = Path(temp)
        source, binary, trace = (directory / name for name in ("replay.rs", "replay", "graph.txt"))
        source.write_text(harness())
        subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(binary)],
                       cwd=ROOT, check=True)
        with trace.open("w") as output:
            subprocess.run([binary], stdout=output, check=True)
        subprocess.run(["lake", "build", "Fastpq.QuadraticLedger", "Fastpq.Security.PrivacyAffine"],
                       cwd=lean, check=True)
        subprocess.run(["lake", "env", "lean", "--run", "tools/FastpqDegreeReplay.lean", str(trace)],
                       cwd=lean, check=True)


if __name__ == "__main__":
    main()
