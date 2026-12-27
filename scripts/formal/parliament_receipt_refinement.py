#!/usr/bin/env python3
"""Match the receipt program interpreted in Lean to the selected data-model methods."""

import argparse
import json
from pathlib import Path
import re
import subprocess

from parliament_ballot_ir import TYPES, declaration as rust_type
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
CRATE = ROOT / "crates/iroha_data_model/src"
LEAN = ROOT / "formal/lean"
RECEIPTS = "governance/anonymous_ballot/runtime_enactment.rs"

# The module locator otherwise refuses all enclosing inner attributes. This one
# changes a test-only lint level and is present in the production crate root.
_TEST_LINT = re.compile(
    r"#!\s*\[\s*cfg_attr\s*\(\s*test\s*,\s*expect\s*\(\s*clippy\s*::\s*large_stack_arrays"
    r"\s*,\s*reason\s*=\s*\)\s*\)\s*\]"
)


def sources() -> dict[str, str]:
    """Locate the functions through the production module tree, preserving original tokens."""
    for path, declaration in [
        ("lib.rs", "pub mod governance;"),
        ("governance/mod.rs", "pub mod anonymous_ballot;"),
        ("governance/anonymous_ballot.rs", "mod runtime_enactment;"),
    ]:
        code = _source_code((CRATE / path).read_text())
        if path == "lib.rs":
            code = _TEST_LINT.sub(lambda m: " " * len(m[0]), code)
        _declaration(code, declaration, None, path)

    source = (CRATE / RECEIPTS).read_text()
    code = _source_code(source)
    # Read the actual variants and check their full Rust token list against the
    # closed Lean status table. The shared type reader rejects conditional variants.
    items = {"status": _source_code(rust_type(TYPES, "pub enum GovernanceAttemptStatusV1 {"))}
    for key, owner, start in [
        ("validate", "RuntimeEnactmentReceiptV1", "pub fn validate("),
        ("check_next", "RuntimeEnactmentResultsV1", "fn check_next("),
        ("validate_ordered", "RuntimeEnactmentResultsV1", "pub fn validate_ordered("),
        ("admit", "RuntimeEnactmentResultsV1", "pub fn admit("),
        ("fits", "RuntimeEnactmentResultsV1", "#[must_use] pub fn fits("),
        ("count_fits", "RuntimeEnactmentResultsV1", "fn count_fits("),
        ("new", "RuntimeEnactmentResultsV1", "#[must_use] pub const fn new("),
        ("finish", "RuntimeEnactmentResultsV1", "#[must_use] pub fn finish("),
    ]:
        items[key] = read_body(source, code, start, owner, RECEIPTS)
    for key, name in [("count", "RUNTIME_ENACTMENT_RESULTS_PER_BLOCK_V1"),
                      ("frame", "RUNTIME_ENACTMENT_RECEIPT_MAX_BYTES_V1")]:
        hit = _declaration(code, f"pub const {name}:", None, RECEIPTS)
        item = source[hit.start():code.index(";", hit.end()) + 1]
        # Compare the value of an unsuffixed decimal literal regardless of digit grouping.
        items[key] = re.sub(r"(?<==)(\s*)([0-9]+(?:_[0-9]+)*)(\s*;)$",
                            lambda m: m[1] + str(int(m[2])) + m[3], item)
    return items


def lean_rules() -> dict[str, str]:
    """Render the very same program whose acceptance and store effects are proved."""
    subprocess.run(["lake", "build", "ParliamentUpgrade.ReceiptRefinement"], cwd=LEAN, check=True)
    return json.loads(subprocess.check_output(
        ["lake", "env", "lean", "--run", "tools/ParliamentReceiptRust.lean"], cwd=LEAN, text=True,
    ))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check the source correspondence (default)")
    parser.parse_args()
    try:
        match_rust_tokens(sources(), lean_rules(), ROOT)
    except (ValueError, OSError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print("The Rust receipt custody methods match the interpreted and proved Lean program.")


if __name__ == "__main__":
    main()
