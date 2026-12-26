#!/usr/bin/env python3
"""Extract the compact RS16 workspace splits and parity preparation coordinates into Lean."""

import argparse
from pathlib import Path
import re
from string import Template
import tomllib

from sumeragi_rust_source import _declaration, _source_code, _token_pattern, match_rust_tokens, read_body
from sumeragi_weight_refinement import (
    COMPACT, LINE, MANIFEST, ROOT, RS16, _BASIS, _IMPORTS, _MODULES, _bindings, load_sources,
)

OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityWorkRules.lean"
_SHAPE = """pub fn new(payload: usize, k: usize, m: usize, maximum_row: usize) -> Result<Self, Rs16Error> {
    let n = k.checked_add(m).ok_or(Rs16Error)?;
    if payload == 0 || k == 0 || m == 0 || n > u16::MAX as usize ||
        maximum_row < 2 || !maximum_row.is_multiple_of(2) { return Err(Rs16Error); }
    let capacity = k.checked_mul(maximum_row).ok_or(Rs16Error)?;
    let stripes = payload.div_ceil(capacity);
    let remaining = payload - (stripes - 1) * capacity;
    let terminal_row = remaining.div_ceil(2 * k).checked_mul(2).ok_or(Rs16Error)?;
    let chunks = stripes.checked_mul(n).ok_or(Rs16Error)?;
    let encoded = (stripes - 1).checked_mul(maximum_row)
        .and_then(|v| v.checked_add(terminal_row)).and_then(|v| v.checked_mul(n)).ok_or(Rs16Error)?;
    let workspace = k.checked_mul(m + $VECTORS).ok_or(Rs16Error)?;
    Ok(Self { payload, k, m, maximum_row, stripes, terminal_row, chunks, encoded, workspace, })
}"""
_WORK = """fn new(shape: CompactShape, workspace: &'a mut [u16]) -> Self {
    let (nodes, rest) = workspace.split_at_mut(shape.$NODES);
    let (weights, rest) = rest.split_at_mut(shape.$WEIGHTS);
    let (coefficients, rest) = rest.split_at_mut(shape.$COEFFICIENTS);
    Self { nodes, weights, coefficients, parity: &mut rest[..shape.$ROWS * shape.$COLS], }
}"""
_PREPARE = """fn prepare(weights: &mut [u16], parity: &mut [u16]) -> Result<(), Rs16Error> {
    let k = weights.len();
    systematic_weights(weights)?;
    for (row, coefficients) in parity.chunks_exact_mut(k).enumerate() {
        interpolation_row(gf_pow($TARGET + row), (0..k).map(gf_pow), weights, coefficients)?;
    }
    Ok(())
}"""
_CALLER_GUARD = """payload.len() != self.payload || codeword.len() != self.encoded
    || workspace.len() < self.workspace { return Err(Rs16Error); }
    let work = Work::new(self, workspace);
    prepare(work.weights, work.parity)?;"""
_CALLER_PREFIXES = {
    "encode_with_backend": ("""fn encode_with_backend(self, payload: &[u8], codeword: &mut [u8],
        workspace: &mut [u16], backend: Backend,) -> Result<(), Rs16Error> { if """ + _CALLER_GUARD, "}"),
    "reconstruct_with_backend": ("""fn reconstruct_with_backend(self, received: &[Option<&[u8]>],
        payload: &mut [u8], codeword: &mut [u8], workspace: &mut [u16],
        mut verify_original_row: impl FnMut(usize, &[u8]) -> bool, backend: Backend,) -> Result<(), Rs16Error> {
        if received.len() != self.chunks || """ + _CALLER_GUARD + """
        let n = self.k + self.m;
        for stripe in 0..self.stripes {
            let row_bytes = self.row_bytes(stripe);
            let rows = &received[stripe * n..(stripe + 1) * n];
            let mut selected_parity =
                line::select_basis(rows, row_bytes, work.nodes, work.weights, work.coefficients)?;""", "}}"),
}
_ITEMS = {
    "basis": (LINE, None, "pub(super) fn select_basis(", _BASIS),
    "work_type": (COMPACT, None, "struct Work<", """struct Work<'a> {
        nodes: &'a mut [u16], weights: &'a mut [u16], coefficients: &'a mut [u16], parity: &'a mut [u16], }"""),
    "shape": (COMPACT, "CompactShape", "pub fn new(payload:", _SHAPE),
    "work": (COMPACT, "impl <'a> Work<'a>", "fn new(shape:", _WORK),
    "prepare": (RS16, None, "fn prepare(", _PREPARE),
}


def generate(sources: dict[Path, str]) -> str:
    """Bind the owning library and complete Rust items, including the actual field operands."""
    manifest = tomllib.loads(sources[MANIFEST])
    package = manifest.get("package", {})
    if (package.get("name") != "iroha_primitives" or
            not (package.get("autolib", True) or "lib" in manifest) or
            manifest.get("lib", {}).get("path", "src/lib.rs") != "src/lib.rs"):
        raise ValueError("Unexpected RS16 library target")
    code = {path: _source_code(sources[path]) for path in (*_MODULES, LINE)}
    items, expected, values = {}, {}, {}
    for path, declaration in _MODULES.items():
        hit = _declaration(code[path], _source_code(declaration), None, str(path))
        name = "owner_" + path.stem
        items[name], expected[name] = sources[path][hit.start():hit.end()], declaration
    # Verify the checked module bindings, including the origin of prepare and field functions.
    for path in _IMPORTS:
        _bindings(code[path], path)
        for index, declaration in enumerate(_IMPORTS[path]):
            hit = _declaration(code[path], declaration, None, str(path))
            name = f"import_{path.stem}_{index}"
            items[name], expected[name] = sources[path][hit.start():hit.end()], declaration
    # Bind the prefix starting at the function signature, not an unreachable matching fragment.
    for name, (prefix, close) in _CALLER_PREFIXES.items():
        item = read_body(sources[COMPACT], code[COMPACT], f"fn {name}(", "CompactShape", str(COMPACT))
        hit = re.match(_token_pattern(prefix), _source_code(item))
        if not hit:
            raise ValueError(f"Unsupported RS16 workspace guard or slice wiring in {name}")
        items[name], expected[name] = item[:hit.end()] + close, prefix + close
    for name, (path, owner, head, template) in _ITEMS.items():
        item = read_body(sources[path], code[path], head, owner, str(path))
        pieces = re.split(r"\$([A-Z]+)", template)
        captures = {"VECTORS": "0|[1-9][0-9]{0,2}", "TARGET": "k|row"}
        pattern = r"\s*".join(
            f"(?P<{piece}>{captures.get(piece, 'k|m')})" if i % 2 else _token_pattern(piece)
            for i, piece in enumerate(pieces)
        )
        matched = re.fullmatch(pattern, _source_code(item).strip())
        if not matched:
            raise ValueError(f"Unsupported RS16 workspace rule in {name}")
        values.update(matched.groupdict())
        items[name], expected[name] = item, Template(template).substitute(values)
    match_rust_tokens(items, expected, ROOT)
    definitions = []
    for name, args, expression in (
        ("required", ("k", "m"), f"k * (m + {values['VECTORS']})"),
        ("nodes", ("k", "m"), values["NODES"]),
        ("weights", ("k", "m"), values["WEIGHTS"]),
        ("coefficients", ("k", "m"), values["COEFFICIENTS"]),
        ("parity", ("k", "m"), f"{values['ROWS']} * {values['COLS']}"),
        ("target", ("k", "row"), f"{values['TARGET']} + row"),
    ):
        binders = " ".join(a if re.search(rf"\b{a}\b", expression) else f"_{a}" for a in args)
        definitions.append(f"def {name} ({binders} : Nat) : Nat := {expression}")
    return ("/-! Generated by `scripts/formal/sumeragi_workspace_refinement.py --write`.\n"
            "CompactShape workspace size, Work splits and parity preparation target. -/\n"
            "namespace Sumeragi.Availability.WorkRules\n\n" + "\n".join(definitions)
            + "\n\nend Sumeragi.Availability.WorkRules\n")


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
        elif result != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("Stale compact RS16 workspace rules; review and run --write")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print("Compact RS16 workspace and parity preparation rules match.")


if __name__ == "__main__":
    main()
