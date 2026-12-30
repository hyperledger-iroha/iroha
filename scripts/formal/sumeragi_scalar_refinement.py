#!/usr/bin/env python3
"""Extract the portable RS16 threshold and check both scalar write loops with the pinned rustc."""

import argparse
from pathlib import Path
import re

import sumeragi_kernel_refinement as kernel
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = kernel.ROOT
DA = Path("crates/iroha_sumeragi/src/availability.rs")
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityScalarRules.lean"
_SCALAR = """fn scalar(coefficients: &[u16], sources: &[&[u8]], destination: &mut [u8], accumulate: bool) {
    if destination.len() < SMALL_ROW_BYTES {
        let mut tables = [NibbleTables::ZERO; GROUP];
        for (table, coefficient) in tables.iter_mut().zip(coefficients) {
            *table = NibbleTables::new(*coefficient);
        }
        tail(&tables[..coefficients.len()], sources, destination, 0, accumulate,);
        return;
    }
    for (index, (coefficient, source)) in coefficients.iter().zip(sources).enumerate() {
        let tables = ByteTables::new(*coefficient);
        let pairs = destination.as_chunks_mut::<2>().0.iter_mut().zip(source.as_chunks::<2>().0);
        if index == 0 && !accumulate {
            for (output, input) in pairs {
                *output = tables.mul(u16::from_le_bytes(*input)).to_le_bytes();
            }
        } else {
            for (output, input) in pairs {
                let product = tables.mul(u16::from_le_bytes(*input)) ^ u16::from_le_bytes(*output);
                *output = product.to_le_bytes();
            }
        }
    }
}"""
_TAIL = """fn tail(tables: &[NibbleTables], sources: &[&[u8]], destination: &mut [u8],
    offset: usize, accumulate: bool,) {
    for position in (offset..destination.len()).step_by(2) {
        let mut value = if accumulate {
            u16::from_le_bytes([destination[position], destination[position + 1]])
        } else { 0 };
        for (table, source) in tables.iter().zip(sources) {
            value ^= table.mul(u16::from_le_bytes([source[position], source[position + 1]]));
        }
        destination[position..position + 2].copy_from_slice(&value.to_le_bytes());
    }
}"""


_COMBINE = """#[allow(single_use_lifetimes)] pub(super) fn combine<'a>(
    terms: impl IntoIterator<Item = (u16, &'a [u8])>, destination: &mut [u8], backend: Backend,
) {
    assert!(destination.len().is_multiple_of(2), "RS16 rows hold whole symbols");
    let mut coefficients = [0u16; GROUP];
    let mut sources: [&[u8]; GROUP] = [&[]; GROUP];
    let mut pending = 0;
    let mut accumulate = false;
    for (coefficient, source) in terms {
        if coefficient == 0 { continue; }
        assert_eq!(source.len(), destination.len(), "RS16 rows share one width");
        coefficients[pending] = coefficient;
        sources[pending] = source;
        pending += 1;
        if pending == GROUP {
            apply(backend, &coefficients, &sources, destination, accumulate);
            pending = 0;
            accumulate = true;
        }
    }
    if pending != 0 {
        apply(backend, &coefficients[..pending], &sources[..pending], destination, accumulate,);
    } else if !accumulate { destination.fill(0); }
}"""
_APPLY = """#[allow(unsafe_code)] fn apply(
    backend: Backend, coefficients: &[u16], sources: &[&[u8]], destination: &mut [u8], accumulate: bool,
) {
    assert!(coefficients.len() == sources.len() && coefficients.len() <= GROUP);
    assert!(destination.len().is_multiple_of(2) && sources.iter().all(|source| source.len() == destination.len()));
    match backend {
        Backend::Scalar => scalar(coefficients, sources, destination, accumulate),
        #[cfg(all(feature = "simd-accel", any(target_arch = "x86", target_arch = "x86_64")))]
        Backend::Avx2 => unsafe { avx2::apply(coefficients, sources, destination, accumulate) },
        #[cfg(all(feature = "simd-accel", target_arch = "aarch64"))]
        Backend::Neon => unsafe { neon::apply(coefficients, sources, destination, accumulate) },
    }
}"""


def load_sources(root: Path = ROOT) -> dict[Path, str]:
    return {**kernel.load_sources(root), DA: (root / DA).read_text(encoding="utf-8")}


def generate(sources: dict[Path, str]) -> str:
    """Check the active kernel module and table operations before translating scalar writes."""
    kernel.generate(sources)
    path = kernel.KERNEL
    source, code = sources[path], _source_code(sources[path])
    items, expected, definitions = {}, {}, []
    for owner, head, name in (
        (path, "const SMALL_ROW_BYTES: usize =", "smallRowBytes"),
        (path, "const GROUP: usize =", "group"),
        (DA, "pub const MAX_DA_DATA_SHARDS: u16 =", "maxDataShards"),
    ):
        masked = _source_code(sources[owner])
        hit = _declaration(masked, head, None, str(owner))
        end = masked.index(";", hit.end()) + 1
        bound = re.fullmatch(r"\s*(0|[1-9][0-9]{0,9})\s*;", masked[hit.end():end])
        if not bound:
            raise ValueError(f"Unsupported scalar bound for {name}")
        items[name] = sources[owner][hit.start():end]
        expected[name] = f"{head} {bound[1]};"
        definitions.append(f"def {name} : Nat := {bound[1]}")
    for name, head, template in (
        ("scalar", "fn scalar(", _SCALAR),
        ("tail", "fn tail(", _TAIL),
        ("combine", "#[allow(single_use_lifetimes)] pub(super) fn combine<'a>(", _COMBINE),
        ("apply", "#[allow(unsafe_code)] fn apply(", _APPLY),
    ):
        items[name] = read_body(source, code, head, None, str(path))
        expected[name] = template
    match_rust_tokens(items, expected, ROOT)
    return ("/-! Generated by `scripts/formal/sumeragi_scalar_refinement.py --write`. -/\n"
            "namespace Sumeragi.Availability.ScalarRules\n\n"
            + "\n".join(definitions) + "\n\nend Sumeragi.Availability.ScalarRules\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        generated = generate(load_sources())
        if args.write:
            OUTPUT.write_text(generated, encoding="utf-8")
        elif generated != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("Stale RS16 scalar row threshold")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("Native scalar RS16 short- and long-row writes match.")


if __name__ == "__main__":
    main()
