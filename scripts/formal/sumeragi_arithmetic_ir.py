#!/usr/bin/env python3
"""Translate optimized Rust quorum and pacemaker arithmetic into Lean expression trees.

Requires the repository's pinned rustc and its x86_64-unknown-linux-gnu stdlib
(rustup target add x86_64-unknown-linux-gnu). No linker is used. --check compares
the derived module with the checkout. --write regenerates it for review and proof.
Compiler output is confined to a temporary directory. No Cargo build is required.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_pacemaker_ir import rust_source as pacemaker_source

OUTPUT = ROOT / "formal/lean/Sumeragi/ArithmeticPrograms.lean"
TARGET = "x86_64-unknown-linux-gnu"
TYPES = "crates/iroha_sumeragi/src/types.rs"
SIGNATURES = {"fault_threshold": ([64], 64), "quorum": ([64], 64), "pm_level": ([32, 32, 64], 32)}
SSA = r"%[-.a-zA-Z_0-9]+"
WORD = r"(?:32|64)"
RANGE = r"range\(i(?P<rw>32|64) (?P<lo>[0-9]+), (?P<hi>[0-9]+)\)"
ATTR = r"(?:noundef )?(?:range\(i(?:32|64) [0-9]+, [0-9]+\) )?"


class Unsupported(ValueError):
    """Compiler output lies outside the checked scalar fragment."""


def check_module_links(source: str) -> None:
    """The active crate must load the two reviewed source modules by their normal paths."""
    code = mask_rust_comments(source)
    for name in ("types", "pacemaker"):
        links = list(re.finditer(rf"\bpub\s+mod\s+{name}\s*;", code))
        if len(links) != 1:
            raise Unsupported(f"expected a unique crate module for {name}")
        prefix = code[:links[0].start()].rstrip()
        if prefix.count("{") != prefix.count("}") or not prefix.endswith((";", "}")):
            raise Unsupported(f"unexpected {name} module attribute or enclosing scope")
        if re.search(r"\bmacro_rules!\s*cfg\b|#\[\s*macro_use\b|\binclude!\s*\(", prefix):
            raise Unsupported(f"unreviewed crate-level macro bindings before {name}")


def check_quorum_scope(source: str, line: int) -> None:
    code = mask_rust_comments(source)
    prefix = "".join(code.splitlines(keepends=True)[:line - 1]).rstrip()
    if prefix.count("{") != prefix.count("}") or not prefix.endswith((";", "}")):
        raise Unsupported("quorum function has an unexpected enclosing scope or attribute")
    # The isolated bodies resolve usize and cfg! from the Rust prelude. Reject
    # imports or generated items that could shadow those names at module scope.
    for match in re.finditer(r"\buse\s+[^;]+;|\b(?:type|struct|enum|union|mod)\s+usize\b|"
                             r"\b\w+!\s*[({\[]|\bmacro_rules\s*!", code):
        before = code[:match.start()]
        if before.count("{") != before.count("}"):
            continue
        binding = match[0]
        if not binding.startswith("use") or re.search(r"\b(?:usize|cfg)\b|\*", binding):
            raise Unsupported(f"unreviewed quorum module binding: {binding}")


def rust_source() -> str:
    parts = []
    check_module_links((ROOT / TYPES).with_name("lib.rs").read_text(encoding="utf-8"))
    source = (ROOT / TYPES).read_text(encoding="utf-8")
    for name in ("fault_threshold", "quorum"):
        _, line, item = rust_item(f"{TYPES}::pub const fn {name}(")
        check_quorum_scope(source, line)
        parts.append(item)
        parts.append(
            f'#[unsafe(no_mangle)] pub extern "C" fn ir_{name}(n: usize) -> usize {{ {name}(n) }}'
        )
    return "\n".join(parts) + "\n" + pacemaker_source()


def compile_ir(source: str, overflow_checks: bool) -> str:
    with tempfile.TemporaryDirectory(prefix="sumeragi-llvm-") as directory:
        root = Path(directory)
        crate = root / "rules.rs"
        output = root / "rules.ll"
        crate.write_text(source, encoding="utf-8")
        subprocess.run(
            [
                "rustc", "--target", TARGET, "--edition=2024", "--crate-type=lib", "--emit=llvm-ir",
                "-C", "opt-level=2", "-C", "panic=abort", "-C", "target-cpu=generic",
                "-C", f"overflow-checks={'yes' if overflow_checks else 'no'}",
                str(crate), "-o", str(output),
            ],
            cwd=ROOT, check=True,
        )
        return output.read_text(encoding="utf-8")


def with_attrs(attrs: str, width: int, expr: str) -> str:
    # Every input is a concrete word. A failed instruction/range check propagates
    # none through the strict expression, so noundef is already enforced.
    annotation = attrs.strip().removeprefix("noundef").strip()
    if not annotation:
        return expr
    match = re.fullmatch(RANGE, annotation)
    if match and int(match["rw"]) == width:
        lo, hi = int(match["lo"]), int(match["hi"])
        if 0 <= lo < hi < 2**width:
            return f"(.range {lo} {hi} {expr})"
    raise Unsupported(f"unsupported i{width} attribute {attrs!r}")


def separate_operands(text: str) -> list[str]:
    # The only nested comma accepted by the operand grammar is in a range.
    return re.split(r", (?![0-9]+\))", text) if text else []


class Body:
    """Translate one straight-line SSA body, tracking each definition and width."""

    def __init__(self):
        self.names: dict[str, tuple[int, str]] = {}
        self.lines: list[str] = []
        self.used: set[str] = set()

    def bind(self, name: str, width: int, expression: str) -> None:
        if name in self.names:
            raise Unsupported(f"redefined register {name}")
        var = f"v{len(self.names)}"
        self.lines.append(f"  let {var} : Expr {width} := {expression}")
        self.names[name] = width, var

    def value(self, token: str, width: int) -> str:
        if re.fullmatch(r"[0-9]+", token) and int(token) < 2**width:
            return f"(.lit {token})"
        if token in self.names and self.names[token][0] == width:
            self.used.add(token)
            return self.names[token][1]
        raise Unsupported(f"invalid i{width} operand {token}")

    def typed_value(self, raw: str, width: int) -> str:
        match = re.fullmatch(rf"i{width} (?P<attrs>{ATTR})(?P<val>{SSA}|[0-9]+)", raw)
        if not match:
            raise Unsupported(f"invalid i{width} operand {raw}")
        return with_attrs(match["attrs"], width, self.value(match["val"], width))

    def instruction(self, line: str) -> None:
        assignment = re.fullmatch(rf"({SSA}) = (.+)", line)
        if not assignment:
            raise Unsupported(f"unsupported instruction {line}")
        dest, rhs = assignment.groups()
        op = re.fullmatch(rf"(sub(?: nuw)?|udiv) i({WORD}) ([^,]+), (.+)", rhs)
        if op:
            opcode, w, lhs, rhs = op.groups()
            width = int(w)
            ctor = {"sub": "sub false", "sub nuw": "sub true", "udiv": "udiv"}[opcode]
            self.bind(dest, width, f".{ctor} {self.value(lhs, width)} {self.value(rhs, width)}")
            return
        cast = re.fullmatch(rf"(zext|trunc(?: nuw)?) i({WORD}) ({SSA}) to i({WORD})", rhs)
        if cast:
            opcode, src, reg, dst = cast.groups()
            width, target = int(src), int(dst)
            if width == target or (opcode == "zext") != (width < target):
                raise Unsupported(f"invalid integer cast {line}")
            ctor = {"zext": "zext", "trunc": "trunc false", "trunc nuw": "trunc true"}[opcode]
            self.bind(dest, target, f".{ctor} {self.value(reg, width)}")
            return
        call = re.fullmatch(
            rf"(?:tail )?call (?P<attrs>{ATTR})i(?P<w>{WORD}) @llvm\."
            rf"(?P<op>uadd\.sat|usub\.sat|umin)\.i(?P=w)\((?P<operands>.*)\)", rhs,
        )
        if call:
            width = int(call["w"])
            operands = separate_operands(call["operands"])
            if len(operands) != 2:
                raise Unsupported(f"invalid intrinsic arity {line}")
            lhs, rhs = (self.typed_value(arg, width) for arg in operands)
            ctor = {"uadd.sat": "uaddSat", "usub.sat": "usubSat", "umin": "umin"}[call["op"]]
            self.bind(dest, width, with_attrs(call["attrs"], width, f"(.{ctor} {lhs} {rhs})"))
            return
        raise Unsupported(f"unsupported computation {line}")


def check_function_attrs(ir: str, group: str | None) -> None:
    if not group:
        return
    matches = re.findall(rf"^attributes {group} = \{{ (.+) \}}$", ir, flags=re.MULTILINE)
    if len(matches) != 1:
        raise Unsupported(f"unresolved attribute group {group}")
    # The supported bodies always return and cannot access memory or unwind.
    # Frame/probe/cpu attributes govern code generation downstream of this IR.
    inert = {"mustprogress", "nofree", "norecurse", "nosync", "nounwind", "willreturn",
             "memory(none)", "nonlazybind", "uwtable", "uwtable(sync)", '"probe-stack"="inline-asm"'}
    for attr in matches[0].split():
        if attr not in inert and not re.fullmatch(r'"(?:frame-pointer|target-cpu)"="[-a-zA-Z0-9]+"', attr):
            raise Unsupported(f"unsupported function attribute {attr}")


def translate(ir: str, name: str, lean_name: str) -> str:
    args, result_width = SIGNATURES[name]
    symbol = name if name == "pm_level" else f"ir_{name}"
    starts = [
        idx for idx, line in enumerate(ir.splitlines())
        if line.startswith("define ") and f"@{symbol}(" in line
    ]
    if len(starts) != 1:
        raise Unsupported(f"expected one definition of {symbol}, found {len(starts)}")
    lines = ir.splitlines()[starts[0]:]
    header = re.fullmatch(
        rf"define (?:dso_local )?(?P<attrs>{ATTR})i{result_width} @{symbol}\((?P<args>.*?)\)"
        r"(?: (?:local_)?unnamed_addr)?(?: (?P<group>#[0-9]+))?"
        r"(?: personality ptr @rust_eh_personality)?(?: !guid ![0-9]+)? \{",
        lines[0],
    )
    if not header:
        raise Unsupported(f"unsupported definition {lines[0]}")
    check_function_attrs(ir, header["group"])
    formals = separate_operands(header["args"])
    if len(formals) != len(args):
        raise Unsupported(f"{symbol} arity changed")
    body = Body()
    for i, (arg, width) in enumerate(zip(formals, args, strict=True)):
        param = re.fullmatch(rf"i{width} (?P<attrs>{ATTR})(?P<reg>{SSA})", arg)
        if not param:
            raise Unsupported(f"{symbol} invalid parameter {arg}")
        # Input constraints change the domain, including when an input is unused.
        if param["attrs"].strip() not in ("", "noundef"):
            raise Unsupported(f"{symbol} constrained argument domain: {arg}")
        body.bind(param["reg"], width, f".arg {i}")
    if lines[1].strip() != "start:":
        raise Unsupported(f"{symbol} missing single entry block")
    params = set(body.names)
    for idx, line in enumerate(lines[2:], start=2):
        line = line.strip()
        end = re.fullmatch(rf"ret i{result_width} ({SSA}|[0-9]+)", line)
        if end:
            if lines[idx+1:idx+2] != ["}"]:
                raise Unsupported(f"{symbol} extra blocks after return")
            value = with_attrs(header["attrs"], result_width, body.value(end[1], result_width))
            if body.names.keys() - body.used - params:
                raise Unsupported(f"{symbol} has an unevaluated instruction")
            return "\n".join([f"def {lean_name} : Expr {result_width} :=", *body.lines, "  " + value])
        body.instruction(line)
    raise Unsupported(f"{symbol} missing return")


def generate() -> str:
    expected = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    compiler = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    if f"release: {expected}" not in compiler.splitlines():
        raise Unsupported(f"expected the repository toolchain rustc {expected}")
    source = rust_source()
    checked = compile_ir(source, True)
    unchecked = compile_ir(source, False)
    defs = []
    for name in SIGNATURES:
        defs.append(translate(checked, name, name))
        other = translate(unchecked, name, name)
        if name == "quorum":
            defs.append(translate(unchecked, name, "quorum_unchecked"))
        elif other != defs[-1]:
            raise Unsupported(f"{name} differs between overflow-check configurations")
    return (
        "import Sumeragi.ArithmeticIR\n\n"
        "/-! Generated by scripts/formal/sumeragi_arithmetic_ir.py from rustc LLVM IR. -/\n"
        "namespace Sumeragi.ArithmeticPrograms\nopen ArithmeticIR\n\n"
        + "\n\n".join(defs) + "\n\nend Sumeragi.ArithmeticPrograms\n"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        compiled = generate()
        if args.write:
            OUTPUT.write_text(compiled, encoding="utf-8")
        elif not OUTPUT.is_file() or OUTPUT.read_text(encoding="utf-8") != compiled:
            parser.exit(1, f"{OUTPUT.name} differs from the compiled Rust rules\n")
    except (ValueError, OSError, RuntimeError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"could not extract Sumeragi arithmetic: {exc}\n")
    print(f"{OUTPUT.name} matches the compiled Rust arithmetic.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
