#!/usr/bin/env python3
"""Translate the Rust RS16 systematic and compact weight workspace coordinates to Lean.

Compare the complete token trees for basis selection, systematic initialization and
in-place compaction with the checkout's pinned rustc. Each accepted variable operand
is emitted into the Lean module that drives the workspace proofs.
"""

import argparse
from pathlib import Path
import re
from string import Template
import tomllib

from sumeragi_rust_source import (
    _declaration, _scope, _source_code, _token_pattern, match_rust_tokens, read_body,
)

ROOT = Path(__file__).resolve().parents[2]
CRATE = Path("crates/iroha_primitives/src")
MANIFEST = CRATE.parent / "Cargo.toml"
RS16 = CRATE / "erasure/rs16.rs"
COMPACT = CRATE / "erasure/rs16/compact.rs"
LINE = CRATE / "erasure/rs16/compact/line.rs"
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityWeightRules.lean"

_MODULES = {
    CRATE / "lib.rs": "pub mod erasure;",
    CRATE / "erasure/mod.rs": "pub mod rs16;",
    RS16: '#[path = "rs16/compact.rs"] pub mod compact;',
    COMPACT: '#[path = "compact/line.rs"] mod line;',
}
_IMPORTS = {
    RS16: (
        """use std::{collections::VecDeque, sync::{Arc, Mutex, OnceLock,
            atomic::{AtomicBool, Ordering},},};""",
    ),
    COMPACT: (
        """pub use funded::{CodecAllocationError, Encoded, Reconstructed, encode_funded,
            reconstruct_funded, required_backing_bytes,};""",
        "pub use line::repair_line_into;",
        """use super::{Backend, Rs16Error, choose_backend, gf_inv, gf_mul, gf_pow,
            interpolation_row, kernel, prepare, systematic_weights,};""",
        "use std::ops::Range;",
    ),
    LINE: (
        """use super::{Backend, Rs16Error, choose_backend, gf_pow, interpolation_row,
            kernel, selected_weights, systematic_weights,};""",
    ),
}

_SYSTEMATIC = """fn systematic_weights(weights: &mut [u16]) -> Result<(), Rs16Error> {
    let k = weights.len();
    if k == 0 || k > ORDER_MINUS_ONE { return Err(Rs16Error); }
    let first = (1..k).fold(1, |product, j| gf_mul(product, 1 ^ gf_pow(j)));
    weights[$FIRST] = gf_inv(first).ok_or(Rs16Error)?;
    for i in 1..k {
        let divisor = gf_mul(gf_pow(k - 1 - i), 1 ^ gf_pow(i));
        let ratio = gf_mul(1 ^ gf_pow(k - i), gf_inv(divisor).ok_or(Rs16Error)?);
        weights[$SYSTEMATIC_SLOT] = gf_mul(weights[$PREVIOUS], ratio);
    }
    Ok(())
}"""
_SELECTED = """fn selected_weights(
    data: &[Option<&[u8]>], nodes: &[u16], missing: &[u16], weights: &mut [u16],
) -> Result<(), Rs16Error> {
    systematic_weights(weights)?;
    let present = data.len() $PRESENT_OP missing.len();
    let parity_nodes = &nodes[present..];
    for (slot, index) in (0..data.len()).filter(|&i| data[i].is_some()).enumerate() {
        let x = nodes[$NODE];
        let removed = missing.iter().fold(1, |product, node| gf_mul(product, x ^ node));
        let added = parity_nodes.iter().fold(1, |product, node| gf_mul(product, x ^ node));
        weights[$WRITE] = gf_mul(weights[$READ], gf_mul(removed, gf_inv(added).ok_or(Rs16Error)?),);
    }
    for (slot, &x) in nodes.iter().enumerate().skip(present) {
        let denominator = nodes.iter().filter(|&&node| node != x)
            .fold(1, |product, node| gf_mul(product, x ^ node));
        weights[$PARITY_WRITE] = gf_inv(denominator).ok_or(Rs16Error)?;
    }
    Ok(())
}"""
_BASIS = """pub(super) fn select_basis(
    rows: &[Option<&[u8]>], width: usize, nodes: &mut [u16], weights: &mut [u16],
    coefficients: &mut [u16],
) -> Result<usize, Rs16Error> {
    let k = nodes.len();
    let mut selected = 0;
    for (index, row) in rows.iter().enumerate() {
        if let Some(bytes) = row {
            if bytes.len() != width { return Err(Rs16Error); }
            if selected < k { nodes[selected] = gf_pow(index); selected += 1; }
        }
    }
    if selected != k { return Err(Rs16Error); }
    let mut missing = 0;
    for (index, row) in rows[..k].iter().enumerate() {
        if row.is_none() { coefficients[missing] = gf_pow(index); missing += 1; }
    }
    if missing != 0 {
        selected_weights(&rows[..k], nodes, &coefficients[..missing], weights)?;
    }
    Ok(missing)
}"""
_FUNCTIONS = {
    "systematic": (RS16, "fn systematic_weights(", _SYSTEMATIC),
    "selected": (COMPACT, "fn selected_weights(", _SELECTED),
    "basis": (LINE, "pub(super) fn select_basis(", _BASIS),
}
_CONSTANTS = {
    "order": ("const FIELD_ORDER: usize =", "1 << $BITS;"),
    "bound": ("const ORDER_MINUS_ONE: usize =", "FIELD_ORDER - $DELTA;"),
}

_NAT = r"(?:0|[1-9][0-9]{0,3})"
_OPERANDS = {
    "BITS": _NAT, "DELTA": _NAT, "FIRST": _NAT,
    "PREVIOUS": rf"i\s*-\s*{_NAT}",
    "SYSTEMATIC_SLOT": rf"(?:i|{_NAT})",
    "PRESENT_OP": r"[-+]",
    "NODE": r"slot|index", "READ": r"slot|index", "WRITE": r"slot|index",
    "PARITY_WRITE": rf"(?:slot|{_NAT})",
}


def load_sources(root: Path = ROOT) -> dict[Path, str]:
    return {path: (root / path).read_text(encoding="utf-8") for path in (MANIFEST, *_MODULES, LINE)}


def _bindings(code: str, path: Path) -> None:
    """Exclude additional imports, shadowing and traits in each function's module."""
    imports = _IMPORTS[path]
    found = [m for m in re.finditer(r"\buse\b", code) if not _scope(code, m.start())[0]]
    if len(found) != len(imports):
        raise ValueError(f"{path}: unexpected module imports")
    forbidden = {"u16", "u8", "usize", "Option", "Result", "Ok", "Err", "Some", "None", "std"}
    decl = r"\b(?:type|struct|enum|union|mod|fn|static(?:\s+mut)?|const)\s+(?:r#)?(\w+)"
    for hit in re.finditer(decl, code):
        if hit[1] in forbidden and not _scope(code, hit.start())[0]:
            raise ValueError(f"{path}: shadowed Rust name {hit[1]}")
    for hit in re.finditer(r"\b(?:trait\b|extern\s+crate\b|\w+\s*!\s*[({\[]|macro_rules\s*!)", code):
        if not _scope(code, hit.start())[0]:
            raise ValueError(f"{path}: unexpected module trait, external binding or item macro")


def _operands(template: str, item: str, name: str) -> dict[str, str]:
    """Extract from positions inside the entire item before asking rustc to match it."""
    pieces = re.split(r"\$([A-Z_]+)", template)
    if len(pieces) == 1:
        return {}
    fragments = [
        f"(?P<{piece}>{_OPERANDS[piece]})" if index % 2 else _token_pattern(piece)
        for index, piece in enumerate(pieces)
    ]
    hit = re.fullmatch(r"\s*".join(fragments), _source_code(item).strip())
    if hit is None:
        raise ValueError(f"{name}: unsupported RS16 weight rule")
    return {key: re.sub(r"\s+", "", value) for key, value in hit.groupdict().items()}


def _coordinate(name: str, args: tuple[str, ...], expr: str) -> str:
    binders = " ".join(arg if re.search(rf"\b{arg}\b", expr) else "_" + arg for arg in args)
    return f"def {name} ({binders} : Nat) : Nat := {expr}"


def _lean(v: dict[str, str]) -> str:
    fields = [
        f"def maxNodes : Nat := 2 ^ {v['BITS']} - {v['DELTA']}",
        f"def firstSlot : Nat := {v['FIRST']}",
        _coordinate("previous", ("i",), v["PREVIOUS"].replace("-", " - ")),
        _coordinate("systematicSlot", ("i",), v["SYSTEMATIC_SLOT"]),
        _coordinate("presentCount", ("k", "missing"), f"k {v['PRESENT_OP']} missing"),
        _coordinate("compactNode", ("slot", "index"), v["NODE"]),
        _coordinate("compactRead", ("slot", "index"), v["READ"]),
        _coordinate("compactWrite", ("slot", "index"), v["WRITE"]),
        _coordinate("parityWrite", ("slot",), v["PARITY_WRITE"]),
    ]
    return ("""/-! Generated by `scripts/formal/sumeragi_weight_refinement.py --write`. These are
the read and write positions in the production RS16 weight workspace. -/
namespace Sumeragi.Availability.WeightRules

""" + "\n".join(fields) + "\n\nend Sumeragi.Availability.WeightRules\n")


def generate(sources: dict[Path, str]) -> str:
    """Extract from the supplied crate sources. Check path literals and complete native items."""
    manifest = tomllib.loads(sources[MANIFEST])
    package = manifest.get("package", {})
    no_library = not package.get("autolib", True) and "lib" not in manifest
    if (
        no_library
        or package.get("name") != "iroha_primitives"
        or manifest.get("lib", {}).get("path", "src/lib.rs") != "src/lib.rs"
    ):
        raise ValueError(f"{MANIFEST}: unexpected library target")
    code = {path: _source_code(sources[path]) for path in (*_MODULES, LINE)}
    items, expected, operands = {}, {}, {}

    def check(name: str, item: str, pattern: str) -> None:
        captured = _operands(pattern, item, name)
        operands.update(captured)
        items[name] = item
        expected[name] = Template(pattern).substitute(captured)

    for path, declaration in _MODULES.items():
        # Offsets come from masked text. The token match below checks the original path literal.
        hit = _declaration(code[path], _source_code(declaration), None, str(path))
        check(f"owner_{path.stem}", sources[path][hit.start():hit.end()], declaration)
    for path, imports in _IMPORTS.items():
        _bindings(code[path], path)
        for index, declaration in enumerate(imports):
            hit = _declaration(code[path], declaration, None, str(path))
            check(f"import_{path.stem}_{index}", sources[path][hit.start():hit.end()], declaration)
    for func in ("gf_mul", "gf_inv", "gf_pow"):
        _declaration(code[RS16], f"#[inline] fn {func}(", None, str(RS16))
    for name, (head, tail) in _CONSTANTS.items():
        hit = _declaration(code[RS16], head, None, str(RS16))
        end = code[RS16].index(";", hit.end()) + 1
        check(name, sources[RS16][hit.start():end], head + " " + tail)
    for name, (path, declaration, pattern) in _FUNCTIONS.items():
        item = read_body(sources[path], code[path], declaration, None, str(path))
        check(name, item, pattern)
    bits, delta = int(operands["BITS"]), int(operands["DELTA"])
    if not 1 <= bits <= 16 or delta > 2 ** bits:
        raise ValueError("RS16 field-order expression is outside the reviewed u16 geometry")
    match_rust_tokens(items, expected, ROOT)
    return _lean(operands)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="verify the checked-in Lean rules")
    mode.add_argument("--write", action="store_true", help="regenerate the reviewed Lean rules")
    args = parser.parse_args()
    try:
        generated = generate(load_sources())
        if args.write:
            OUTPUT.write_text(generated, encoding="utf-8")
        elif generated != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("stale RS16 weight rules. Review the native change and run --write")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("RS16 basis selection, systematic initialization and compact weight rules match.")


if __name__ == "__main__":
    main()
