#!/usr/bin/env python3
"""Bind the AVX2 RS16 block, lane shuffle and store operations to their Lean rules."""

import argparse
import re
from string import Template

import sumeragi_scalar_refinement as scalar
from sumeragi_kernel_refinement import KERNEL, ROOT
from sumeragi_rust_source import _source_code, _token_pattern, match_rust_tokens, read_body

OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityAvx2Rules.lean"
_HEAD = '#[cfg(all(feature = "simd-accel", any(target_arch = "x86", target_arch = "x86_64")))] #[allow(unsafe_code)] mod avx2'

_MODULE = '''#[cfg(all(
    feature = "simd-accel",
    any(target_arch = "x86", target_arch = "x86_64")
))]
#[allow(unsafe_code)]
mod avx2 {
    use super::{GROUP, NibbleTables, tail};
    use arch::{
        __m256i, _mm_loadu_si128, _mm256_and_si256, _mm256_broadcastsi128_si256,
        _mm256_loadu_si256, _mm256_packus_epi16, _mm256_set1_epi8, _mm256_set1_epi16,
        _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_storeu_si256,
        _mm256_unpackhi_epi8, _mm256_unpacklo_epi8, _mm256_xor_si256,
    };
    #[cfg(target_arch = "x86")]
    use std::arch::x86 as arch;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64 as arch;
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn apply(
        coefficients: &[u16],
        sources: &[&[u8]],
        destination: &mut [u8],
        accumulate: bool,
    ) {
        let mut tables = [NibbleTables::ZERO; GROUP];
        for (table, coefficient) in tables.iter_mut().zip(coefficients) {
            *table = NibbleTables::new(*coefficient);
        }
        let tables = &tables[..coefficients.len()];
        let len = destination.len();
        let output = destination.as_mut_ptr();
        let mut offset = 0;
        unsafe {
            let low_bytes = _mm256_set1_epi16($LOWMASK);
            let nibble = _mm256_set1_epi8($MASK);
            while offset + $LARGE <= len {
                let mut product_low = _mm256_setzero_si256();
                let mut product_high = _mm256_setzero_si256();
                for (table, source) in tables.iter().zip(sources) {
                    let input = source.as_ptr().add(offset);
                    let first = _mm256_loadu_si256(input.cast());
                    let second = _mm256_loadu_si256(input.add(32).cast());
                    let (low, high) = split(first, second, low_bytes);
                    let (term_low, term_high) = multiply(table, low, high, nibble);
                    product_low = _mm256_xor_si256(product_low, term_low);
                    product_high = _mm256_xor_si256(product_high, term_high);
                }
                let mut first = _mm256_unpacklo_epi8(product_low, product_high);
                let mut second = _mm256_unpackhi_epi8(product_low, product_high);
                if accumulate {
                    first = _mm256_xor_si256(first, _mm256_loadu_si256(output.add(offset).cast()));
                    second = _mm256_xor_si256(
                        second,
                        _mm256_loadu_si256(output.add(offset + 32).cast()),
                    );
                }
                _mm256_storeu_si256(output.add(offset).cast(), first);
                _mm256_storeu_si256(output.add(offset + 32).cast(), second);
                offset += $LARGE;
            }
            if offset + $SMALL <= len {
                let mut product_low = _mm256_setzero_si256();
                let mut product_high = _mm256_setzero_si256();
                for (table, source) in tables.iter().zip(sources) {
                    let first = _mm256_loadu_si256(source.as_ptr().add(offset).cast());
                    let (low, high) = split(first, _mm256_setzero_si256(), low_bytes);
                    let (term_low, term_high) = multiply(table, low, high, nibble);
                    product_low = _mm256_xor_si256(product_low, term_low);
                    product_high = _mm256_xor_si256(product_high, term_high);
                }
                let mut first = _mm256_unpacklo_epi8(product_low, product_high);
                if accumulate {
                    first = _mm256_xor_si256(first, _mm256_loadu_si256(output.add(offset).cast()));
                }
                _mm256_storeu_si256(output.add(offset).cast(), first);
                offset += $SMALL;
            }
        }
        tail(tables, sources, destination, offset, accumulate);
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn split(first: __m256i, second: __m256i, low_bytes: __m256i) -> (__m256i, __m256i) {
        (
            _mm256_packus_epi16(
                _mm256_and_si256(first, low_bytes),
                _mm256_and_si256(second, low_bytes),
            ),
            _mm256_packus_epi16(
                _mm256_srli_epi16::<$PACKSHIFT>(first),
                _mm256_srli_epi16::<$PACKSHIFT>(second),
            ),
        )
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn broadcast(row: &[u8; 16]) -> __m256i {
        unsafe { _mm256_broadcastsi128_si256(_mm_loadu_si128(row.as_ptr().cast())) }
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn multiply(
        tables: &NibbleTables,
        low: __m256i,
        high: __m256i,
        nibble: __m256i,
    ) -> (__m256i, __m256i) {
        unsafe {
            let nibbles = [
                _mm256_and_si256(low, nibble),
                _mm256_and_si256(_mm256_srli_epi16::<$SHIFT>(low), nibble),
                _mm256_and_si256(high, nibble),
                _mm256_and_si256(_mm256_srli_epi16::<$SHIFT>(high), nibble),
            ];
            let mut product_low = _mm256_setzero_si256();
            let mut product_high = _mm256_setzero_si256();
            for (position, nibbles) in nibbles.into_iter().enumerate() {
                product_low = _mm256_xor_si256(
                    product_low,
                    _mm256_shuffle_epi8(broadcast(&tables.0[position]), nibbles),
                );
                product_high = _mm256_xor_si256(
                    product_high,
                    _mm256_shuffle_epi8(broadcast(&tables.0[$BASE + position]), nibbles),
                );
            }
            (product_low, product_high)
        }
    }
}'''

_RULES = {
    "MASK": ("nibbleMask", "UInt8"), "LOWMASK": ("lowMask", "UInt16"),
    "PACKSHIFT": ("packShift", "Nat"), "SHIFT": ("digitShift", "Nat"),
    "BASE": ("highBase", "Nat"), "LARGE": ("largeBytes", "Nat"),
    "SMALL": ("smallBytes", "Nat"),
}


def body(source):
    code = _source_code(source)
    item = read_body(source, code, _source_code(_HEAD), None, str(KERNEL))
    return "\n".join(line for line in item.splitlines() if not line.strip().startswith("///"))


def generate(sources):
    """Translate repeated immediates after checking the entire target-specific module."""
    scalar.generate(sources)
    module = body(sources[KERNEL])
    seen = set()
    pattern = []
    for i, part in enumerate(re.split(r"\$([A-Z]+)", _source_code(_MODULE))):
        if not i % 2:
            pattern.append(_token_pattern(part))
        elif part in seen:
            pattern.append(f"(?P={part})")
        else:
            seen.add(part)
            pattern.append(f"(?P<{part}>0x[0-9a-fA-F]{{1,4}}|[0-9]{{1,3}})")
    matched = re.fullmatch(r"\s*".join(pattern), _source_code(module).strip())
    if not matched:
        raise ValueError("Unsupported AVX2 lane pack, shuffle or store operation")
    values = matched.groupdict()
    match_rust_tokens({"avx2": module}, {"avx2": Template(_MODULE).substitute(values)}, ROOT)
    rules = [f"def {name} : {ty} := {int(values[key], 0)}" for key, (name, ty) in _RULES.items()]
    return ("/-! Generated by `scripts/formal/sumeragi_avx2_refinement.py --write`. -/\n"
            "namespace Sumeragi.Availability.Avx2Rules\n\n" + "\n".join(rules)
            + "\n\nend Sumeragi.Availability.Avx2Rules\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        generated = generate(scalar.load_sources())
        if args.write:
            OUTPUT.write_text(generated, encoding="utf-8")
        elif generated != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("Stale RS16 AVX2 shuffle rules")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("Native AVX2 RS16 packing, shuffles and stores match.")


if __name__ == "__main__":
    main()
