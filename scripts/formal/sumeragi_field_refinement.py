#!/usr/bin/env python3
"""Translate the RS16 field table rules and check the interpolation row that consumes them."""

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
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityFieldRules.lean"

_MODULES = {CRATE / "lib.rs": "pub mod erasure;", CRATE / "erasure/mod.rs": "pub mod rs16;"}
_IMPORT = """use std::{collections::VecDeque, sync::{Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},},};"""
_CONSTANTS = {
    "order": ("const FIELD_ORDER: usize =", "1 << $bits;"),
    "period": ("const ORDER_MINUS_ONE: usize =", "FIELD_ORDER - $delta;"),
    "mask": ("const FIELD_MASK: u32 =", "$mask;"),
    "poly": ("const FIELD_POLY: u32 =", "$poly;"),
}

_FIELD = """struct FieldTables { exp: Vec<u16>, log: Vec<u16>, }"""
_TABLES = """fn tables() -> &'static FieldTables {
    static TABLES: OnceLock<FieldTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut exp = vec![0u16; ORDER_MINUS_ONE * $copies];
        let mut log = vec![0u16; FIELD_ORDER];
        let mut value: u32 = $seed;
        for (idx, slot) in exp.iter_mut().take(ORDER_MINUS_ONE).enumerate() {
            let value_u16 = u16::try_from(value).expect("rs16 field element out of range");
            let idx_u16 = u16::try_from(idx).expect("rs16 log index out of range");
            *slot = value_u16;
            log[usize::from(value_u16)] = idx_u16;
            value <<= $shift;
            if (value & FIELD_MASK) $test 0 { value ^= FIELD_POLY; }
            value &= FIELD_MASK - $trim;
        }
        let (lower, upper) = exp.split_at_mut(ORDER_MINUS_ONE);
        upper.copy_from_slice(lower);
        FieldTables { exp, log }
    })
}"""
_MUL = """#[inline] fn gf_mul(a: u16, b: u16) -> u16 {
    if a $azero 0 $either b $bzero 0 { return 0; }
    let tables = tables();
    let log_a = tables.log[a as usize] as usize;
    let log_b = tables.log[b as usize] as usize;
    tables.exp[log_a $mulop log_b]
}"""
_INV = """#[inline] fn gf_inv(value: u16) -> Option<u16> {
    if value $izero 0 { return None; }
    let tables = tables();
    let log_v = tables.log[value as usize] as usize;
    Some(tables.exp[ORDER_MINUS_ONE $invop log_v])
}"""
_POW = """#[inline] fn gf_pow(exp: usize) -> u16 {
    let tables = tables();
    tables.exp[exp $powop ORDER_MINUS_ONE]
}"""
_INTERPOLATION = """fn interpolation_row(
    at: u16, nodes: impl Iterator<Item = u16> + Clone, weights: &[u16], coefficients: &mut [u16],
) -> Result<(), Rs16Error> {
    let numerator = nodes.clone().fold(1, |product, node| gf_mul(product, at ^ node));
    for ((out, weight), node) in coefficients.iter_mut().zip(weights).zip(nodes) {
        let reciprocal = gf_inv(at ^ node).ok_or(Rs16Error)?;
        *out = gf_mul(gf_mul(numerator, reciprocal), *weight);
    }
    Ok(())
}"""
_ITEMS = {
    "layout": ("struct FieldTables", _FIELD),
    "tables": ("fn tables(", _TABLES),
    "mul": ("#[inline] fn gf_mul(", _MUL),
    "inv": ("#[inline] fn gf_inv(", _INV),
    "pow": ("#[inline] fn gf_pow(", _POW),
    "interpolation": ("fn interpolation_row(", _INTERPOLATION),
}
_LIMITS = {
    "bits": (1, 16), "delta": (0, 65535), "mask": (1, 0xFFFFFFFF),
    "poly": (0, 0xFFFFFFFF), "copies": (1, 4), "seed": (0, 65535), "shift": (0, 31),
    "trim": (0, 65535),
}
_NUM = r"(?:0x[0-9A-Fa-f]+(?:_[0-9A-Fa-f]+)*|0|[1-9][0-9]*(?:_[0-9]+)*)"
_GRAMMAR = {
    **dict.fromkeys(_LIMITS, _NUM),
    **dict.fromkeys(("azero", "bzero", "izero", "test"), r"==|!="),
    "either": r"\|\||&&", "mulop": r"[+^]", "invop": r"[-+]", "powop": r"[%/]",
}


def load_sources(root: Path = ROOT) -> dict[Path, str]:
    return {path: (root / path).read_text(encoding="utf-8") for path in (MANIFEST, *_MODULES, RS16)}


def _bindings(code: str, path: Path) -> None:
    """Check textual macro scope and the type, standard macro and trait names used by the items."""
    # A parent's textual macro or macro_use child applies inside a subsequent child module.
    ancestors = r"(?:\bmacro_rules\s*!|#\s*\[\s*(?:macro_use|cfg_attr\s*\([^\]]*\bmacro_use))"
    for m in re.finditer(ancestors, code):
        if not _scope(code, m.start())[0]:
            raise ValueError(f"{path}: unreviewed textual macro scope")
    if path != RS16:
        return
    imports = [m for m in re.finditer(r"\buse\b", code) if not _scope(code, m.start())[0]]
    if len(imports) != 1:
        raise ValueError(f"{path}: unexpected module imports")
    protected = {"Vec", "std", "vec", "OnceLock", "Option", "None", "Some", "u16", "u32", "usize",
                 "Result", "Ok", "Iterator", "Clone"}
    names = r"\b(?:type|struct|enum|union|mod|fn|static(?:\s+mut)?|const)\s+(?:r#)?(\w+)"
    for m in re.finditer(names, code):
        if m[1] in protected and not _scope(code, m.start())[0]:
            raise ValueError(f"{path}: shadowed Rust binding {m[1]}")
    for m in re.finditer(r"\b(?:trait\b|extern\s+crate\b|\w+\s*!\s*[({\[])", code):
        if not _scope(code, m.start())[0]:
            raise ValueError(f"{path}: unreviewed trait, external binding or item macro")


def _extract(pattern: str, source: str, name: str) -> dict[str, str]:
    parts = re.split(r"\$([a-z]+)", _source_code(pattern))
    if len(parts) == 1:
        return {}
    tokens = [
        f"(?P<{part}>{_GRAMMAR[part]})" if i % 2 else _token_pattern(part)
        for i, part in enumerate(parts)
    ]
    m = re.fullmatch(r"\s*".join(tokens), _source_code(source).strip())
    if not m:
        raise ValueError(f"{name}: unsupported RS16 field table rule")
    captured = m.groupdict()
    for key, value in captured.items():
        if key in _LIMITS:
            lo, hi = _LIMITS[key]
            if not lo <= int(value, 0) <= hi:
                raise ValueError(f"{name}: {key} exceeds the reviewed native bounds")
    return captured


def _lean(v: dict[str, str]) -> str:
    numbers = {key: int(v[key], 0) for key in _LIMITS}
    order = 2 ** numbers["bits"]
    period = order - numbers["delta"]
    if period <= 0 or numbers["trim"] > numbers["mask"]:
        raise ValueError("field table size or mask subtraction outside the native unsigned bounds")
    mask = f"0x{numbers['mask']:X}"
    poly = f"0x{numbers['poly']:X}"
    mul = "+" if v["mulop"] == "+" else "^^^"
    return f"""/-! Generated from the native RS16 field table constructor and its three readers by
`scripts/formal/sumeragi_field_refinement.py --write`. -/
namespace Sumeragi.Availability.FieldRules

def order : Nat := 2 ^ {numbers['bits']}
def period : Nat := order - {numbers['delta']}
def expSize : Nat := period * {numbers['copies']}
def initial : BitVec 32 := {numbers['seed']}

def next (v : BitVec 32) : BitVec 32 :=
  let shifted := v <<< {numbers['shift']}
  let reduced := if shifted &&& {mask} {v['test']} 0 then shifted ^^^ {poly} else shifted
  reduced &&& ({mask} - {numbers['trim']})

def mulZero (a b : UInt16) : Bool := a {v['azero']} 0 {v['either']} b {v['bzero']} 0
def invZero (a : UInt16) : Bool := a {v['izero']} 0
def mulIndex (a b : Nat) : Nat := a {mul} b
def invIndex (a : Nat) : Nat := period {v['invop']} a
def powIndex (i : Nat) : Nat := i {v['powop']} period

end Sumeragi.Availability.FieldRules
"""


def generate(sources: dict[Path, str]) -> str:
    """Translate only the whole unconditional native items in the production library target."""
    manifest = tomllib.loads(sources[MANIFEST])
    package = manifest.get("package", {})
    if (
        package.get("name") != "iroha_primitives"
        or manifest.get("lib", {}).get("path", "src/lib.rs") != "src/lib.rs"
        or not package.get("autolib", True) and "lib" not in manifest
    ):
        raise ValueError(f"{MANIFEST}: unexpected library target")
    code = {path: _source_code(sources[path]) for path in (*_MODULES, RS16)}
    items, expected, operands = {}, {}, {}

    def whole(name: str, source: str, pattern: str) -> None:
        captured = _extract(pattern, source, name)
        items[name] = source
        expected[name] = Template(pattern).substitute(captured)
        operands.update(captured)

    for path, pattern in {**_MODULES, RS16: _IMPORT}.items():
        _bindings(code[path], path)
        hit = _declaration(code[path], pattern, None, str(path))
        whole(f"scope_{path.stem}", sources[path][hit.start():hit.end()], pattern)
    for name, (declaration, tail) in _CONSTANTS.items():
        hit = _declaration(code[RS16], declaration, None, str(RS16))
        end = code[RS16].index(";", hit.end()) + 1
        whole(name, sources[RS16][hit.start():end], declaration + " " + tail)
    for name, (declaration, pattern) in _ITEMS.items():
        whole(name, read_body(sources[RS16], code[RS16], declaration, None, str(RS16)), pattern)
    match_rust_tokens(items, expected, ROOT)
    return _lean(operands)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        generated = generate(load_sources())
        if args.write:
            OUTPUT.write_text(generated, encoding="utf-8")
        elif generated != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("stale RS16 field rules. Review the native change and run --write")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print("The RS16 field table constructor, three readers and interpolation row match.")


if __name__ == "__main__":
    main()
