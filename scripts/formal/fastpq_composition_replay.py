#!/usr/bin/env python3
"""Run the checkout's 301-entry composition dot products, then replay them in Lean."""

from pathlib import Path
import subprocess
import tempfile

import fastpq_composition_refinement as projection
from isi_catalog import ROOT, rust_item

P = 2**64 - 2**32 + 1
FIELD = "crates/fastpq_prover/src/field.rs"


def cases():
    """Include a zero challenge, 149 accumulator carries, sparse and dense quartics."""
    edge = [P - 1] * 301
    sparse = [0] * 301
    sparse[0], sparse[149], sparse[300] = 1, P - 1, 37
    dense = [(i**7 + 31*i + P - 99) % P for i in range(301)]
    return [
        ([0] * 4, edge),
        ([2**48, 0, 0, 0], edge),  # lambda squared is -1
        ([0, 1, 0, 0], sparse),
        ([1, 2, 3, 4], dense),
        ([P - 1, P - 2, P - 3, P - 4], edge),
    ]


def reference(challenge, row):
    """Independent Horner evaluation with unbounded integers modulo X^4 - 7."""
    acc = [0] * 4
    for word in reversed(row):
        for _ in range(2):
            product = [0] * 7
            for i, x in enumerate(acc):
                for j, y in enumerate(challenge):
                    product[i+j] += x*y
            for i in range(3):
                product[i] += 7*product[i+4]
            acc = [v % P for v in product[:4]]
        acc[0] = (acc[0] + word) % P
    return acc


def harness():
    """Use the actual weight loop and lane expression with zero OOD answers."""
    files = projection.sources()
    projection.check(files, projection.LEAN.read_text(), projection.TRACE.read_text())
    source = files[projection.COMPOSITION]
    start = source.index("let lambda_squared = lambda.mul(lambda);")
    loop = source[start:source.index("Ok(QueryComposition {", start)]
    start = source.index("let row = F::new(self.weights.")
    dot = source[start:source.index("let interpolated =", start)]
    items = "\n".join(rust_item(f"{FIELD}::{name}")[2] for name in (
        "const GOLDILOCKS_MODULUS_V1:", "const EPSILON_V1:", "const FP4_NON_RESIDUE_V1:",
        "const DOT_CHUNK_TERMS_V1:", "fn add_base(left:", "fn add_canonical(",
        "fn sub_canonical(", "fn reduce_base(", "fn reduce_wide(", "fn dot_base(",
        "struct WideSum {", "impl WideSum {",
    ))
    fp4 = rust_item(f"{FIELD}::struct GoldilocksFp4V1 {{")[2]
    methods = "\n".join(rust_item(f"{FIELD}::{name}")[2] for name in (
        "const ZERO:", "const ONE:", "fn new(coefficients:", "fn coefficients(self)",
        "fn add(self, other:", "fn mul(self, other:",
    ))
    return f"""{items}
#[derive(Clone, Copy)]
{fp4}
impl GoldilocksFp4V1 {{ {methods} }}
use GoldilocksFp4V1 as F;
const TRACE_COLUMNS: usize = 301;
struct Batch {{ trace: [[F; 2]; 301], weights: [[u64; 301]; 4] }}
impl Batch {{
    fn run(&mut self, lambda: F, trace: &[u64]) -> [u64; 4] {{
        {loop}
        self.weights = weights;
        {dot}
        row.coefficients()
    }}
}}
fn main() {{
    for line in std::io::stdin().lines() {{
        let words: Vec<u64> = line.unwrap().split_whitespace().map(|s| s.parse().unwrap()).collect();
        assert_eq!(words.len(), 305);
        let lambda = F::new(words[..4].try_into().unwrap()).unwrap();
        let mut batch = Batch {{ trace: [[F::ZERO; 2]; 301], weights: [[0; 301]; 4] }};
        let [a,b,c,d] = batch.run(lambda, &words[4..]);
        println!("{{a}} {{b}} {{c}} {{d}}");
    }}
}}
"""


def main():
    """Require exact agreement with Python and Lean on the same compiled capture."""
    with tempfile.TemporaryDirectory(prefix="fastpq-composition-") as temp:
        directory = Path(temp)
        source, binary, trace = (directory / name for name in ("replay.rs", "replay", "trace"))
        source.write_text(harness())
        subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(binary)],
                       cwd=ROOT, check=True)
        vectors = cases()
        lines = [" ".join(map(str, challenge + row)) for challenge, row in vectors]
        output = subprocess.run([binary], input="\n".join(lines) + "\n", stdout=subprocess.PIPE,
                                text=True, check=True).stdout.splitlines()
        for i, ((challenge, row), result) in enumerate(zip(vectors, output, strict=True)):
            if list(map(int, result.split())) != reference(challenge, row):
                raise ValueError(f"compiled weighted row {i} differs from Horner evaluation")
        trace.write_text("".join(f"{line} {result}\n" for line, result in zip(lines, output, strict=True)))
        lean = ROOT / "formal/lean"
        subprocess.run(["lake", "build", "Fastpq.CompositionEvaluation"], cwd=lean, check=True)
        subprocess.run(["lake", "env", "lean", "--run", "tools/FastpqCompositionReplay.lean",
                        str(trace)], cwd=lean, check=True)


if __name__ == "__main__":
    main()
