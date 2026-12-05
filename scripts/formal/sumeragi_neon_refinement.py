#!/usr/bin/env python3
"""Check the NEON RS16 module and extract its nibble mask and high-table address."""

import argparse
import re
from string import Template

import sumeragi_scalar_refinement as scalar
from sumeragi_rust_source import _source_code, match_rust_tokens, read_body

ROOT = scalar.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityNeonRules.lean"
_HEAD = '#[cfg(all(feature = "simd-accel", target_arch = "aarch64"))] #[allow(unsafe_code)] mod neon'
_MODULE = """#[cfg(all(feature = "simd-accel", target_arch = "aarch64"))]
#[allow(unsafe_code)]
mod neon {
    use super::{GROUP, NibbleTables, tail};
    use std::arch::aarch64::{
        uint8x16_t, uint8x16x2_t, uint8x16x4_t, vandq_u8, vdupq_n_u8, veorq_u8, vld1q_u8_x4,
        vld2q_u8, vqtbl1q_u8, vshrq_n_u8, vst2q_u8,
    };
    #[doc = r" NEON pass: `LD2` splits 16 symbols into low and high bytes, eight `TBL` lookups form"]
    #[doc = r" each product, and `ST2` re-interleaves the accumulated little-endian symbols."]
    #[doc = r""]
    #[doc = r" # Safety"]
    #[doc = r" NEON must be available, at most [`GROUP`] terms may be given, and every source must"]
    #[doc = r" hold exactly `destination.len()` bytes."]
    #[target_feature(enable = "neon")]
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
            let mask = vdupq_n_u8($MASK);
            let zero = uint8x16x2_t(vdupq_n_u8(0), vdupq_n_u8(0));
            while offset + 64 <= len {
                let (mut first, mut second) = if accumulate {
                    (
                        vld2q_u8(output.add(offset)),
                        vld2q_u8(output.add(offset + 32)),
                    )
                } else {
                    (zero, zero)
                };
                for (table, source) in tables.iter().zip(sources) {
                    let (low, high) = load(table);
                    let input = source.as_ptr().add(offset);
                    first = multiply_add(first, vld2q_u8(input), low, high, mask);
                    second = multiply_add(second, vld2q_u8(input.add(32)), low, high, mask);
                }
                vst2q_u8(output.add(offset), first);
                vst2q_u8(output.add(offset + 32), second);
                offset += 64;
            }
            if offset + 32 <= len {
                let mut block = if accumulate {
                    vld2q_u8(output.add(offset))
                } else {
                    zero
                };
                for (table, source) in tables.iter().zip(sources) {
                    let (low, high) = load(table);
                    block = multiply_add(
                        block,
                        vld2q_u8(source.as_ptr().add(offset)),
                        low,
                        high,
                        mask,
                    );
                }
                vst2q_u8(output.add(offset), block);
                offset += 32;
            }
        }
        tail(tables, sources, destination, offset, accumulate);
    }
    #[doc = r" Load the low-byte and high-byte table quadruples of one coefficient."]
    #[inline]
    unsafe fn load(tables: &NibbleTables) -> (uint8x16x4_t, uint8x16x4_t) {
        let base = tables.0.as_ptr().cast::<u8>();
        unsafe { (vld1q_u8_x4(base), vld1q_u8_x4(base.add($HIGH))) }
    }
    #[doc = r" `accumulator ^ coefficient * symbols` for 16 symbols split into low and high bytes."]
    #[inline]
    unsafe fn multiply_add(
        accumulator: uint8x16x2_t,
        symbols: uint8x16x2_t,
        low: uint8x16x4_t,
        high: uint8x16x4_t,
        mask: uint8x16_t,
    ) -> uint8x16x2_t {
        unsafe {
            let n0 = vandq_u8(symbols.0, mask);
            let n1 = vshrq_n_u8::<4>(symbols.0);
            let n2 = vandq_u8(symbols.1, mask);
            let n3 = vshrq_n_u8::<4>(symbols.1);
            let product_low = veorq_u8(
                veorq_u8(vqtbl1q_u8(low.0, n0), vqtbl1q_u8(low.1, n1)),
                veorq_u8(vqtbl1q_u8(low.2, n2), vqtbl1q_u8(low.3, n3)),
            );
            let product_high = veorq_u8(
                veorq_u8(vqtbl1q_u8(high.0, n0), vqtbl1q_u8(high.1, n1)),
                veorq_u8(vqtbl1q_u8(high.2, n2), vqtbl1q_u8(high.3, n3)),
            );
            uint8x16x2_t(
                veorq_u8(accumulator.0, product_low),
                veorq_u8(accumulator.1, product_high),
            )
        }
    }
}"""


def generate(sources):
    """Match the complete feature-bound module, including intrinsic imports and tails."""
    scalar.generate(sources)
    path = scalar.kernel.KERNEL
    code = _source_code(sources[path])
    module = read_body(sources[path], code, _source_code(_HEAD), None, str(path))
    params = {}
    masked = _source_code(module)
    for name, pattern in (
        ("MASK", r"let\s+mask\s*=\s*vdupq_n_u8\s*\(\s*(0x[0-9A-Fa-f]{1,2}|[0-9]{1,3})\s*\)"),
        ("HIGH", r"vld1q_u8_x4\s*\(\s*base\s*\.\s*add\s*\(\s*([0-9]{1,3})\s*\)\s*\)"),
    ):
        matches = re.findall(pattern, masked)
        if len(matches) != 1:
            raise ValueError(f"Unsupported RS16 NEON {name} operand")
        params[name] = matches[0]
    match_rust_tokens({"neon": module}, {"neon": Template(_MODULE).substitute(params)}, ROOT)
    return ("/-! Generated by `scripts/formal/sumeragi_neon_refinement.py --write`. -/\n"
            "namespace Sumeragi.Availability.NeonRules\n\n"
            f"def mask : UInt8 := {params['MASK']}\n"
            f"def highOffset : Nat := {params['HIGH']}\n\nend Sumeragi.Availability.NeonRules\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        rules = generate(scalar.load_sources())
        if args.write:
            OUTPUT.write_text(rules, encoding="utf-8")
        elif rules != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("Stale RS16 NEON rules")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("NEON RS16 intrinsic operands and traversal match.")


if __name__ == "__main__":
    main()
