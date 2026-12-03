#!/usr/bin/env python3
"""Compile the checkout's CPU transform and check both directions in Lean."""
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

SOURCE = "crates/fastpq_prover/src/"


def harness():
    field = SOURCE + "field.rs"
    words = "\n".join(rust_item(f"{field}::{name}")[2] for name in (
        "const GOLDILOCKS_MODULUS_V1:", "const EPSILON_V1:", "fn add_base(left:",
        "fn sub_base(left:", "fn mul_base(left:", "fn add_canonical(", "fn sub_canonical(",
        "fn reduce_base(", "fn reduce_wide(",
    ))
    root = rust_item(f"{SOURCE}backend/deep_geometry.rs::const LDE_ROOT:")[2]
    return f"#![allow(dead_code)]\nmod field {{ {words} }}\nmod geometry {{ {root} }}\nmod cyclotomic;\n" + CAPTURE


PERMUTATION = r"""
pub(super) fn reversed_indices(bits: u32) -> Vec<u64> {
    let mut indices: Vec<_> = (0..(1_u64 << bits)).collect();
    if bits > 0 { bit_reverse(&mut indices, bits); }
    indices
}
"""


CAPTURE = r"""
use cyclotomic::{Domain, fft, ifft};
use field::{GOLDILOCKS_MODULUS_V1 as P, mul_base};

fn sample(i: usize, n: usize) -> u64 {
    if n > 64 && ![0, 1, n/2-1, n/2, n/2+1, n-1].contains(&i) {
        return 0;
    }
    match i % 5 {
        0 => u64::MAX,
        1 => P + (i % 17) as u64,
        2 => P - 1,
        3 => (i*i*i+193) as u64,
        _ => u64::MAX - (i*31) as u64,
    }
}

fn main() {
    for bits in [0, 1, 2, 3, 4, 5, 6, 12, 13] {
        let n = 1 << bits;
        let mut generator = geometry::LDE_ROOT;
        for _ in bits..23 { generator = mul_base(generator, generator); }
        let d = Domain { log_size: bits, generator };
        let raw: Vec<_> = (0..n).map(|i| sample(i,n)).collect();
        let mut forward = raw.clone();
        let mut inverse = raw.clone();
        fft(&mut forward, d);
        ifft(&mut inverse, d);
        let reversed = cyclotomic::reversed_indices(bits);
        println!("{bits} {generator}");
        for i in 0..n { println!("{} {} {}", reversed[i], forward[i], inverse[i]); }
    }
}
"""


def main():
    with tempfile.TemporaryDirectory(prefix="fastpq-transform-") as temp:
        directory = Path(temp)
        source, binary, trace = (directory / name for name in ("replay.rs", "replay", "outputs.txt"))
        kernel = ROOT / SOURCE / "cyclotomic.rs"
        (directory / "cyclotomic.rs").write_text(kernel.read_text() + PERMUTATION)
        source.write_text(harness())
        subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(binary)],
                       cwd=ROOT, check=True)
        with trace.open("w") as out:
            subprocess.run([binary], stdout=out, check=True)
        lean = ROOT / "formal/lean"
        subprocess.run(["lake", "build", "Fastpq.RadixSchedule", "Fastpq.FieldInverse", "Fastpq.Geometry"], cwd=lean, check=True)
        subprocess.run(["lake", "env", "lean", "--run", "tools/FastpqTransformReplay.lean", str(trace)],
                       cwd=lean, check=True)


if __name__ == "__main__":
    main()
