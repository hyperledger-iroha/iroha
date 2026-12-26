#!/usr/bin/env python3
"""Extract scalar RS16 table rules and check complete Rust items with the pinned rustc."""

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
KERNEL = CRATE / "erasure/rs16/kernel.rs"
REFERENCE = CRATE / "erasure/rs16/reference.rs"
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityKernelRules.lean"

_MODULES = {
    CRATE / "lib.rs": ("pub mod erasure;",),
    CRATE / "erasure/mod.rs": ("pub mod rs16;",),
    RS16: (
        '#[path = "rs16/kernel.rs"] mod kernel;',
        '#[cfg(test)] #[path = "rs16/reference.rs"] mod reference;',
    ),
}
_XTIME = """const fn xtime(value: u16) -> u16 {
    (value << $shift) ^ if value & $mask $test 0 { $feedback } else { 0 }
}"""
_BASIS = """fn basis(coefficient: u16) -> [u16; 16] {
    let mut basis = [0; 16];
    let mut value = coefficient;
    for slot in &mut basis { *slot = value; value = xtime(value); }
    basis
}"""
_PRODUCTS = """fn products<const N: usize>(basis: &[u16; 16], offset: usize) -> [u16; N] {
    let mut products = [0u16; N];
    for value in 1..N {
        products[value] = products[value & (value - $step)] ^
            basis[offset $indexop value.trailing_zeros() as usize];
    }
    products
}"""
_NIBBLE_TYPE = """#[derive(Clone, Copy)] #[repr(C, align(16))]
    pub(super) struct NibbleTables([[u8; 16]; 8]);"""
_BYTE_TYPE = """pub(super) struct ByteTables { low: [u16; 256], high: [u16; 256], }"""
_BYTE = """impl ByteTables {
    pub(super) fn new(coefficient: u16) -> Self {
        let basis = basis(coefficient);
        Self { low: products::<256>(&basis, $lowoff), high: products::<256>(&basis, $highoff), }
    }
    /// Exact product with one symbol from two table lookups.
    pub(super) fn mul(&self, symbol: u16) -> u16 {
        let [low, high] = symbol.to_le_bytes();
        self.low[usize::from(low)] ^ self.high[usize::from(high)]
    }
}"""


def _lookups(half: str) -> str:
    return " ^ ".join(f"table[${half}row{i}][nibbles[${half}digit{i}]]" for i in range(4))


_NIBBLE = """impl NibbleTables {
    const ZERO: Self = Self([[0; 16]; 8]);
    pub(super) fn new(coefficient: u16) -> Self {
        let basis = basis(coefficient);
        let mut tables = Self::ZERO;
        for position in 0..4 {
            let products = products::<16>(&basis, $stride * position);
            for (value, product) in products.iter().enumerate() {
                let [low, high] = product.to_le_bytes();
                tables.0[position][value] = low;
                tables.0[$highbase + position][value] = high;
            }
        }
        tables
    }
    /// Exact product with one symbol; SIMD row tails use the same tables as the vectors.
    pub(super) fn mul(&self, symbol: u16) -> u16 {
        let [low, high] = symbol.to_le_bytes();
        let nibbles = [$byte0 & $mask0, $byte1 >> $shift1,
                       $byte2 & $mask2, $byte3 >> $shift3].map(usize::from);
        let table = &self.0;
        u16::from_le_bytes([""" + _lookups("low") + ", " + _lookups("high") + """,])
    }
}"""

_REFERENCE_MUL = """pub(super) fn mul(a: u16, b: u16) -> u16 {
    let mut shifted = u32::from(a);
    let mut remaining = b;
    let mut product = 0u32;
    while remaining != 0 {
        if remaining & 1 == 1 { product ^= shifted; }
        remaining >>= 1;
        shifted <<= 1;
        if shifted & 0x1_0000 != 0 { shifted ^= POLY; }
    }
    u16::try_from(product).expect("reduced product fits in 16 bits")
}"""
_BODIES = {
    "xtime": (KERNEL, "const fn xtime(", _XTIME),
    "basis": (KERNEL, "fn basis(", _BASIS),
    "products": (KERNEL, "fn products<", _PRODUCTS),
    "byte_type": (KERNEL, "pub(super) struct ByteTables", _BYTE_TYPE),
    "byte_methods": (KERNEL, "impl ByteTables", _BYTE),
    "nibble_methods": (KERNEL, "impl NibbleTables", _NIBBLE),
    "reference_mul": (REFERENCE, "pub(super) fn mul(", _REFERENCE_MUL),
}
# Keep modeled shifts and possible table addresses within the native unsigned types
# and constructor dimensions for every symbol and position.
_LIMITS = {
    "shift": (0, 15), "mask": (0, 65535), "feedback": (0, 65535), "step": (0, 1),
    "lowoff": (0, 8), "highoff": (0, 8), "stride": (0, 4), "highbase": (0, 4),
    "mask0": (0, 15), "mask2": (0, 15), "shift1": (4, 7), "shift3": (4, 7),
    **{f"{half}{field}{i}": (0, last) for half in ("low", "high")
       for field, last in (("row", 7), ("digit", 3)) for i in range(4)},
}
_NUMBER = r"(?:0x[0-9A-Fa-f]{1,4}|0|[1-9][0-9]{0,4})"
_GRAMMAR = {
    **dict.fromkeys(_LIMITS, _NUMBER),
    **dict.fromkeys([f"byte{i}" for i in range(4)], r"low|high"),
    "test": r"!=|==", "indexop": r"[+^]",
}


def load_sources(root: Path = ROOT) -> dict[Path, str]:
    return {p: (root / p).read_text(encoding="utf-8") for p in (MANIFEST, *_MODULES, KERNEL, REFERENCE)}


def _bindings(code: str, path: Path, expected_imports: int) -> None:
    # Exact imports also exclude extension traits that could affect method resolution.
    imports = [m for m in re.finditer(r"\buse\b", code) if not _scope(code, m.start())[0]]
    if len(imports) != expected_imports:
        raise ValueError(f"{path}: unexpected imports")
    protected = {"u8", "u16", "u32", "usize", "Self", "Clone", "Copy", "IntoIterator", "From", "TryFrom"}
    names = r"\b(?:type|struct|enum|union|mod|fn|static(?:\s+mut)?|const)\s+(?:r#)?(\w+)"
    for hit in re.finditer(names, code):
        if hit[1] in protected and not _scope(code, hit.start())[0]:
            raise ValueError(f"{path}: shadowed Rust binding {hit[1]}")
    for hit in re.finditer(r"\b(?:trait\b|extern\s+crate\b|\w+\s*!\s*[({\[]|macro_rules\s*!)", code):
        if not _scope(code, hit.start())[0]:
            raise ValueError(f"{path}: unreviewed module trait, external binding or item macro")


def _extract(template: str, source: str, name: str) -> dict[str, str]:
    pieces = re.split(r"\$([a-z][a-z0-9]*)", _source_code(template))
    if len(pieces) == 1:
        return {}
    fragments = [
        f"(?P<{piece}>{_GRAMMAR[piece]})" if i % 2 else _token_pattern(piece)
        for i, piece in enumerate(pieces)
    ]
    hit = re.fullmatch(r"\s*".join(fragments), _source_code(source).strip())
    if not hit:
        raise ValueError(f"{name}: unsupported RS16 kernel rule")
    for key, value in hit.groupdict().items():
        if key in _LIMITS:
            low, high = _LIMITS[key]
            if not low <= int(value, 0) <= high:
                raise ValueError(f"{name}: {key} outside checked native width or table bounds")
    return hit.groupdict()


def _lean(v: dict[str, str]) -> str:
    def n(key: str) -> int:
        return int(v[key], 0)

    def rows(half: str) -> str:
        return ", ".join(f"({n(f'{half}row{i}')}, {n(f'{half}digit{i}')})" for i in range(4))

    digits = [
        f"({v[f'byte{i}']} &&& 0x{n(f'mask{i}'):02X}).toNat" if i % 2 == 0
        else f"({v[f'byte{i}']} >>> {n(f'shift{i}')}).toNat"
        for i in range(4)
    ]
    # Preserve zero-use bytes only when the accepted digit sources actually reference them.
    halves = {"low": "symbol.toUInt8", "high": "(symbol >>> 8).toUInt8"}
    lets = "\n".join(f"  let {byte} := {expr}" for byte, expr in halves.items()
                     if byte in (v["byte0"], v["byte1"], v["byte2"], v["byte3"]))
    return f"""/-! Generated from the scalar RS16 coefficient tables by
`scripts/formal/sumeragi_kernel_refinement.py --write`. -/
namespace Sumeragi.Availability.KernelRules

def xtime (word : BitVec 16) : BitVec 16 :=
  (word <<< {n('shift')}) ^^^ (if word &&& 0x{n('mask'):04X} {v['test']} 0 then 0x{n('feedback'):04X} else 0)

def previous (value : Nat) : Nat := value &&& (value - {n('step')})
def basisIndex (offset trailing : Nat) : Nat := offset {'+' if v['indexop'] == '+' else '^^^'} trailing
def byteLowOffset : Nat := {n('lowoff')}
def byteHighOffset : Nat := {n('highoff')}
def nibbleOffset (p : Nat) : Nat := {n('stride')} * p
def nibbleHighRow (p : Nat) : Nat := {n('highbase')} + p

def nibbles (symbol : UInt16) : List Nat :=
{lets}
  [{', '.join(digits)}]

def lowRows : List (Nat × Nat) := [{rows('low')}]
def highRows : List (Nat × Nat) := [{rows('high')}]

end Sumeragi.Availability.KernelRules
"""


def generate(sources: dict[Path, str]) -> str:
    """Verify the production and test-only owner paths and translate the checked item operands."""
    manifest = tomllib.loads(sources[MANIFEST])
    package = manifest.get("package", {})
    if (package.get("name") != "iroha_primitives" or manifest.get("lib", {}).get("path", "src/lib.rs") != "src/lib.rs"
            or not package.get("autolib", True) and "lib" not in manifest):
        raise ValueError(f"{MANIFEST}: unexpected library target")
    code = {path: _source_code(sources[path]) for path in (*_MODULES, KERNEL, REFERENCE)}
    items, expected, operands = {}, {}, {}

    def whole(name: str, item: str, pattern: str) -> None:
        captured = _extract(pattern, item, name)
        items[name] = item
        # In a macro argument rustc lowers /// to a doc attribute. Spell the
        # attribute explicitly on the matcher side so rustc matches that token too.
        tokens = re.sub(r'///(.*)', r'#[doc = r"\1"]', pattern)
        expected[name] = Template(tokens).substitute(captured)
        operands.update(captured)

    def exact(path: Path, name: str, pattern: str) -> None:
        hit = _declaration(code[path], _source_code(pattern), None, str(path))
        whole(name, sources[path][hit.start():hit.end()], pattern)

    for path, declarations in _MODULES.items():
        for i, declaration in enumerate(declarations):
            exact(path, f"owner_{path.stem}_{i}", declaration)
    _bindings(code[KERNEL], KERNEL, 1)
    _bindings(code[REFERENCE], REFERENCE, 0)
    exact(KERNEL, "kernel_import", "use super::Backend;")
    exact(KERNEL, "nibble_type", _NIBBLE_TYPE)
    exact(REFERENCE, "reference_poly", "const POLY: u32 = 0x1_100B;")
    for name, (path, declaration, template) in _BODIES.items():
        # Comparing each complete impl also covers associated constants and ordering.
        whole(name, read_body(sources[path], code[path], declaration, None, str(path)), template)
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
            raise ValueError("stale RS16 kernel rules. Review the native change and run --write")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print("Scalar RS16 coefficient tables and the test-only bit-serial multiplication match the reviewed rules.")


if __name__ == "__main__":
    main()
