#!/usr/bin/env python3
"""Capture Rust q77 hash operands, every phase equation and the mask pool.

The first compilation is unmodified. A second pass records the selected
expression IDs immediately after group_phase and must emit the same ledger.
Reconstruct every mask ID and ordered term independently, then import the
graph into the verifier's typed Lean program and replay three input vectors.
"""

import argparse
from contextlib import nullcontext
from pathlib import Path
import subprocess
import tempfile

import fastpq_degree_replay as degree
from fastpq_degree_replay import BACK, HASH, ROOT, SRC, items


EXPORT = r"""
fn observe<'a>(arena: &'a RefCell<Builder>, row: &mut [usize], residues: &[Expression<'a>]) {
    assert!(residues.len() <= row.len());
    for (cell, &expression) in row.iter_mut().zip(residues) {
        if !matches!(expression, Expression::Constant(0)) {
            *cell = expression.id(arena) + 1;
        }
    }
}

fn line(row: impl IntoIterator<Item = impl std::fmt::Display>) {
    let mut it = row.into_iter();
    if let Some(first) = it.next() { print!("{first}"); }
    for entry in it { print!(" {entry}"); }
    println!();
}

pub(super) fn export() {
    let ledger = CompiledLedger::compile();
    let mut sheet = vec![[0; LOCAL_SLOTS + TRANSITION_SLOTS]; PERIOD];
    assert_eq!(ledger, CompiledLedger::capture(&mut sheet));
    line([ledger.nodes.len(), ledger.masks.len(), ledger.reference_residues, ledger.max_degree]);
    for &op in &ledger.nodes {
        let (tag, a, b) = match op {
            Node::Constant(w) => (0,w,0),
            Node::Input(i) => (1,i as u64,0),
            Node::Add(i,j) => (2,i as u64,j as u64),
            Node::Sub(i,j) => (3,i as u64,j as u64),
            Node::Mul(i,j) => (4,i as u64,j as u64),
        };
        line([tag,a,b]);
    }
    for row in sheet { line(row); }
    for mask in &ledger.masks {
        line([mask.runs.len()].into_iter().chain(mask.runs.iter().flat_map(|&(a,b)| [a,b])));
    }
    for terms in ledger.local.iter().chain(&ledger.transitions) {
        line([terms.len()].into_iter().chain(terms.iter().flat_map(|t| [t.expression,t.mask])));
    }
    for sample in 0..3 {
        let input: [u64; INPUT_CELLS] = core::array::from_fn(|j| match sample {
            0 => 1 + 17*j as u64,
            1 => GOLDILOCKS_MODULUS - 1 - 131*j as u64,
            _ => (j as u64).wrapping_mul(0x9e3779b97f4a7c15) % GOLDILOCKS_MODULUS,
        });
        let weights: [u64; PERIOD] = core::array::from_fn(|j| match sample {
            0 => u64::from(j == 0),
            1 => u64::from(j == 407 || j == 408 || j == 511),
            _ => GOLDILOCKS_MODULUS - 1 - 211*j as u64,
        });
        let masks = ledger.mask_values(&weights);
        let mut regs = vec![0; ledger.nodes.len()];
        let out = ledger.evaluate_masks_with_scratch(&masks, &input, &mut regs, mul_mod);
        line(input);
        line(weights);
        line(regs);
        line(out.local.into_iter().chain(out.transitions));
    }
}
"""


def once(text: str, needle: str, replacement: str) -> str:
    """Instrument one exact site, refusing moved or duplicated sites."""
    if text.count(needle) != 1:
        raise ValueError(f"expected one occurrence of {needle[:56]}")
    return text.replace(needle, replacement)


def harness() -> str:
    """Compile the original generator and arithmetic next to a recording pass."""
    source = degree.harness()
    trait = items(SRC + "gadgets/transfer_integer_air.rs", "impl IntegerAirField for u64")
    source = once(source, "mod gadgets { pub mod transfer_integer_air {",
                  "mod gadgets { pub mod transfer_integer_air { use crate::field;\n" + trait)
    compiler = items(HASH, "fn compile()")
    recorded = once(compiler, "fn compile()",
                    "fn capture(sheet: &mut [[usize; LOCAL_SLOTS + TRANSITION_SLOTS]])")
    for owner, width in (("local", "..LOCAL_SLOTS"), ("transitions", "LOCAL_SLOTS..")):
        call = f"group_phase(&arena, phase, &residues, &mut {owner});"
        recorded = once(recorded, call, call + f"\nobserve(&arena,&mut sheet[phase][{width}],&residues);")
    polynomial = items(BACK + "polynomial_field.rs", "impl PolynomialField for u64")
    operations = polynomial[polynomial.index("    fn embed_base("):polynomial.index("    fn inverse(")]
    evaluate = items(HASH, "fn mask_values<", "fn evaluate_masks_with_scratch<")
    return once(source, degree.EXPORT, "\n".join((
        "use crate::field::GOLDILOCKS_MODULUS_V1 as GOLDILOCKS_MODULUS;",
        "trait PolynomialField: IntegerAirField { fn embed_base(v:u64)->Self; fn scale_base(self,v:u64)->Self; }",
        "impl PolynomialField for u64 {", operations, "}",
        "impl CompiledLedger {", recorded, evaluate, "}", EXPORT,
    )))


def schedule(rows: list[list[int]]) -> tuple[list[list[int]], list[list[int]]]:
    """Group each expression by phase, order by ID and intern maximal half-open runs."""
    if len(rows) != 512 or any(len(row) != 680 for row in rows):
        raise ValueError("unexpected phase table dimensions")
    masks = []
    pool = {}
    outputs = []
    for slot in zip(*rows, strict=True):
        groups = {}
        for phase, code in enumerate(slot):
            if code:
                runs = groups.setdefault(code - 1, [])
                if runs and runs[-1] == phase:
                    runs[-1] += 1
                else:
                    runs.extend((phase, phase + 1))
        terms = [len(groups)]
        for node, runs in sorted(groups.items()):
            key = tuple(runs)
            if key not in pool:
                pool[key] = len(masks)
                masks.append([len(runs) // 2, *runs])
            terms.extend((node, pool[key]))
        outputs.append(terms)
    return masks, outputs


def check(trace: Path) -> None:
    """Check the complete pool and both sets of slot terms before Lean replay."""
    lines = [list(map(int, line.split())) for line in trace.read_text().splitlines()]
    n, count, refs, degree_cap = lines[0]
    if n != 3682 or degree_cap != 2 or len(lines) != 1 + n + 512 + count + 680 + 12:
        raise ValueError("unexpected compiler dimensions")
    start = 1 + n
    masks, terms = schedule(lines[start:start + 512])
    start += 512
    if len(masks) != count or masks != lines[start:start + count]:
        raise ValueError("mask pool or phase runs differ")
    if terms != lines[start + count:start + count + 680]:
        raise ValueError("compiled term order or operands differ")
    print(f"Matched {refs} source residues, {count} masks, {sum(m[0] for m in masks)} runs "
          f"and {sum(t[0] for t in terms)} ordered terms.", flush=True)


def capture(work: Path) -> Path:
    """Build an isolated offline emitter and collect the compiler output."""
    work.mkdir(parents=True, exist_ok=True)
    source, binary, trace = (work / name for name in ("capture.rs", "capture", "graph.txt"))
    source.write_text(harness())
    subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(binary)],
                   cwd=ROOT, check=True)
    with trace.open("w") as stream:
        subprocess.run([binary], stdout=stream, check=True)
    return trace


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, help="dedicated output directory")
    args = parser.parse_args()
    with (nullcontext(args.work) if args.work else tempfile.TemporaryDirectory(prefix="q77-air-")) as tmp:
        trace = capture(Path(tmp).resolve())
        check(trace)
        lean = ROOT / "formal/lean"
        subprocess.run(["lake", "build", "Fastpq.Security.ConcreteAir"], cwd=lean, check=True)
        subprocess.run(["lake", "env", "lean", "-s", "65536", "--run",
                        "tools/FastpqConcreteAirReplay.lean", str(trace)], cwd=lean, check=True)


if __name__ == "__main__":
    main()
