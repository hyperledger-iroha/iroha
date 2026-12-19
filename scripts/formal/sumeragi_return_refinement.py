#!/usr/bin/env python3
"""Translate the RS16 decoder's final row and padding checks and verify its byte ranges."""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import _source_code, _token_pattern, match_rust_tokens, read_body
from sumeragi_weight_refinement import COMPACT, ROOT, load_sources
from sumeragi_workspace_refinement import _CALLER_PREFIXES, generate as check_workspace

OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityReturnRules.lean"
# Bind the reconstruction from its signature through Ok(()), including both kernel passes.
_RECONSTRUCT = _CALLER_PREFIXES["reconstruct_with_backend"][0] + """
let stripe_range = self.stripe_range(stripe);
            let (data, parity) = codeword[stripe_range.clone()].split_at_mut(self.k * row_bytes);
            for (row, output) in data.chunks_exact_mut(row_bytes).enumerate() {
                if let Some(present) = rows[row] {
                    output.copy_from_slice(present);
                } else {
                    interpolation_row(
                        gf_pow(row),
                        work.nodes.iter().copied(),
                        work.weights,
                        work.coefficients,
                    )?;
                    kernel::combine(
                        work.coefficients
                            .iter()
                            .copied()
                            .zip(rows.iter().flatten().copied()),
                        output,
                        backend,
                    );
                }
            }
            for (row, (output, coefficients)) in parity
                .chunks_exact_mut(row_bytes)
                .zip(work.parity.chunks_exact(self.k))
                .enumerate()
            {
                match rows[self.k + row] {
                    Some(present) if selected_parity > 0 => {
                        output.copy_from_slice(present);
                        selected_parity -= 1;
                    }
                    _ => kernel::combine(
                        coefficients
                            .iter()
                            .copied()
                            .zip(data.chunks_exact(row_bytes)),
                        output,
                        backend,
                    ),
                }
            }
            for index in stripe * n..(stripe + 1) * n {
                let row = &codeword[self.chunk_range(index).ok_or(Rs16Error)?];
                if received[index].is_some_and(|received| received $COMPARE row)
                    $LOGIC !verify_original_row(index, row)
                {
                    return Err(Rs16Error);
                }
            }
            let offset = stripe * self.k * self.maximum_row;
            let remaining = (self.payload - offset).min(self.k * row_bytes);
            let data = &codeword[stripe_range.start..stripe_range.start + self.k * row_bytes];
            payload[offset..offset + remaining].copy_from_slice(&data[..remaining]);
            if data[remaining..].iter().any(|byte| *byte $PADDING 0) {
                return Err(Rs16Error);
            }
        }
        Ok(())
    }"""

_RANGES = {
    "chunk": """pub fn chunk_range(self, index: usize) -> Option<Range<usize>> {
        if index >= self.chunks {
            return None;
        }
        let n = self.k + self.m;
        let stripe = index / n;
        let row_bytes = self.row_bytes(stripe);
        let start = stripe * n * self.maximum_row + (index % n) * row_bytes;
        Some(start..start + row_bytes)
    }""",
    "stripe": """fn stripe_range(self, stripe: usize) -> Range<usize> {
        let n = self.k + self.m;
        let start = stripe * n * self.maximum_row;
        start..start + n * self.row_bytes(stripe)
    }""",
    "length": """fn row_bytes(self, stripe: usize) -> usize {
        if stripe + 1 == self.stripes {
            self.terminal_row
        } else {
            self.maximum_row
        }
    }""",
}


def generate(sources: dict[Path, str]) -> str:
    """Extract supported rejection operators from the complete active decoder in the checkout."""
    check_workspace(sources)
    source = sources[COMPACT]
    code = _source_code(source)
    reconstruction = read_body(source, code, "fn reconstruct_with_backend(", "CompactShape", str(COMPACT))
    alternatives = {"COMPARE": "!=|==", "LOGIC": r"\|\||&&", "PADDING": "!=|=="}
    pieces = re.split(r"\$([A-Z]+)", _RECONSTRUCT)
    pattern = r"\s*".join(f"(?P<{part}>{alternatives[part]})" if i % 2 else _token_pattern(part)
                           for i, part in enumerate(pieces))
    found = re.fullmatch(pattern, _source_code(reconstruction).strip())
    if not found:
        raise ValueError("Unsupported compact decoder reconstruction or return")
    ops = found.groupdict()
    actual = {"reconstruct": reconstruction}
    expected = {"reconstruct": Template(_RECONSTRUCT).substitute(ops)}
    for name, template in _RANGES.items():
        head = template.split("(", 1)[0] + "("
        actual[name] = read_body(source, code, head, "CompactShape", str(COMPACT))
        expected[name] = template
    match_rust_tokens(actual, expected, ROOT)
    row_test = "!equal" if ops["COMPARE"] == "!=" else "equal"
    pad_test = "byte != 0" if ops["PADDING"] == "!=" else "byte == 0"
    return ("/-! Generated by `scripts/formal/sumeragi_return_refinement.py --write`. -/\n"
            "namespace Sumeragi.Availability.ReturnRules\n\n"
            "def rejectRow (receivedEqual : Option Bool) (commitment : Bool) : Bool :=\n"
            f"  (receivedEqual.any fun equal => {row_test}) {ops['LOGIC']} !commitment\n\n"
            f"def rejectPadding (byte : UInt8) : Bool := {pad_test}\n\n"
            "end Sumeragi.Availability.ReturnRules\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        result = generate(load_sources())
        if args.write:
            OUTPUT.write_text(result, encoding="utf-8")
        elif OUTPUT.read_text(encoding="utf-8") != result:
            raise ValueError("Stale RS16 decoder return rules")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("Compact RS16 reconstruction, byte ranges and return rules match.")


if __name__ == "__main__":
    main()
