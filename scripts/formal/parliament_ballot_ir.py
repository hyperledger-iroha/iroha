#!/usr/bin/env python3
"""Compile the production jury decision and quorum, and translate their integer CFGs to Lean."""

from __future__ import annotations

import argparse
from collections import defaultdict
from pathlib import Path
import re
import subprocess
import tomllib

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_arithmetic_ir import Unsupported, check_function_attrs, compile_ir
from sumeragi_rust_source import _scope, _source_code, read_body

GOV = "crates/iroha_data_model/src/governance/"
TYPES = GOV + "types.rs"
OUTCOME = GOV + "anonymous_ballot/outcome.rs"
CONTEXT = GOV + "anonymous_ballot/context.rs"
BALLOT = GOV + "anonymous_ballot.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/BallotPrograms.lean"
OBSERVATIONS = Path(__file__).with_name("parliament_ballot_probe.rs")
SIGS = {"ballot": (8, [8, 8, 16, 32, 32, 32]), "ballot_quorum": (32, [32])}
SSA = r"%[-.a-zA-Z_0-9]+"
LABEL = r"[-.a-zA-Z_0-9]+"
WIDTH = r"(?:1|8|16|32|64)"


def production_function(path: str, declaration: str, owner: str | None = None) -> str:
    source = (ROOT / path).read_text()
    code = _source_code(source).replace("#[must_use]", " " * len("#[must_use]"))
    return "#[inline(always)]\n" + read_body(source, code, declaration, owner, path)


def item_prefix(path: str, head: str) -> tuple[str, str]:
    """Check the file scope and return the attribute prefix of an actual definition."""
    source = (ROOT / path).read_text()
    code = mask_rust_comments(source)
    hits = list(re.finditer(re.escape(head), code))
    if len(hits) != 1:
        raise Unsupported(f"{path}: expected one {head}")
    start = hits[0].start()
    groups, boundary = _scope(code, start)
    if groups:
        raise Unsupported(f"{head} outside its file scope")
    return code[boundary:start].strip(), source[boundary:start]


def check_sources() -> None:
    lib = "crates/iroha_data_model/src/lib.rs"
    gov = GOV + "mod.rs"
    for path, head in ((lib, "pub mod governance;"), (gov, "pub mod types {"),
                       (gov, "pub mod anonymous_ballot;"), (BALLOT, "mod context;"),
                       (BALLOT, "mod outcome;")):
        if item_prefix(path, head)[0]:
            raise Unsupported(f"unexpected attributes on {head}")
    prefix, source = item_prefix(lib, "pub mod parliament_types;")
    if re.sub(r"\s+", "", prefix) != "#[path=]#[doc(hidden)]":
        raise Unsupported("unexpected attributes on parliament_types")
    # Index the active attribute in the masked text. A comment containing an
    # old path cannot validate a redirected module.
    path_attr = re.search(r"#\s*\[\s*path\s*=\s*\]", mask_rust_comments(source))
    if path_attr is None or not re.fullmatch(
        r'#\s*\[\s*path\s*=\s*"governance/types\.rs"\s*\]', source[path_attr.start():path_attr.end()]
    ):
        raise Unsupported("parliament_types does not load the reviewed types")
    if re.sub(r"\s+", "", mask_rust_comments(rust_item(f"{gov}::pub mod types {{")[2])) != (
            "pubmodtypes{pubusecrate::parliament_types::*;}"):
        raise Unsupported("governance::types is no longer the reviewed re-export")
    for n in ("MIN_SEALED_SEATS_V1", "MAX_SEALED_SEATS_V1", "MIN_TURNOUT_V1"):
        if item_prefix(BALLOT, "pub const " + n + ":")[0]:
            raise Unsupported(f"conditional constant {n}")
    # Reproduce the name resolution of the decision's imports in the standalone probe.
    code = mask_rust_comments((ROOT / OUTCOME).read_text()).split("#[cfg(test)]")[0]
    imports = [re.sub(r"\s+", "", m[0]) for m in re.finditer(r"\buse\s+[^;]+;", code)]
    if imports != ["useiroha_schema::IntoSchema;", "usenorito::codec::{Decode,Encode};",
                   "usesuper::{MAX_SEALED_SEATS_V1,MIN_SEALED_SEATS_V1,MIN_TURNOUT_V1};",
                   "usecrate::{DeriveJsonDeserialize,DeriveJsonSerialize,governance::types::{"
                   "ParliamentBody,RiskTierV1,parliament_quorum_seats_v1},};"]:
        raise Unsupported("unreviewed outcome-module imports")


def declaration(path: str, name: str) -> str:
    """Keep each actual type/field. Drop only codec, formatting and default markers."""
    prefix, _ = item_prefix(path, name)
    attrs = re.findall(r"#\[(\w+)\(([^()]*)\)\]", prefix)
    cleaned = re.sub(r"#\[\w+\([^()]*\)\]", "", prefix).strip()
    derives = {ident.strip() for kind, args in attrs if kind == "derive" for ident in args.split(",")}
    if (cleaned or not {"PartialEq", "Eq", "Copy", "Clone"} <= derives or
            any(kind not in {"derive", "norito", "norito_schema"} for kind, _ in attrs)):
        raise Unsupported(f"unreviewed attributes or equality on {name}")
    item = rust_item(f"{path}::{name}")[2]
    stripped = re.sub(r'^\s*#\[(?:codec\(index = \d+\)|default|error\("[^"]*"\))\]\s*$',
                      "", item, flags=re.M)
    if "#" in mask_rust_comments(stripped):
        raise Unsupported(f"unexpected type attribute in {name}")
    return "#[derive(Clone, Copy, PartialEq, Eq)]\n" + stripped


def rust_source() -> str:
    check_sources()
    types = [declaration(TYPES, "pub enum " + t + " {") for t in ("ParliamentBody", "RiskTierV1")]
    outcomes = [declaration(OUTCOME, "pub " + t + " {") for t in
                ("enum BallotOutcomeV1", "struct BallotDecisionV1", "enum BallotTallyErrorV1",
                 "enum ParliamentDecisionRuleV1")]
    constants = [rust_item(f"{BALLOT}::pub const {n}:")[2] for n in
                 ("MIN_SEALED_SEATS_V1", "MAX_SEALED_SEATS_V1", "MIN_TURNOUT_V1")]
    probe = OBSERVATIONS.read_text()
    # A new native body or risk tier must receive an input tag.
    for item, enum in zip(types, ("ParliamentBody", "RiskTierV1"), strict=True):
        variants = re.findall(r"^\s*(\w+),\s*$", mask_rust_comments(item), re.M)
        observed = re.findall(rf"=> {enum}::(\w+),", probe)
        if not variants or variants != observed:
            raise Unsupported(f"observation tags must cover every {enum} variant in order")
    return "\n".join((
        "#![allow(dead_code)]", "mod governance { pub mod types {", *types,
        production_function(TYPES, "pub const fn parliament_quorum_seats_v1("),
        "} pub mod anonymous_ballot { use super::types::*;", *constants,
        "pub mod context { use super::*;",
        production_function(CONTEXT, "pub fn is_binding_body("),
        "} pub mod outcome { use super::*;", *outcomes, "impl ParliamentDecisionRuleV1 {",
        rust_item(f"{OUTCOME}::pub const V1:")[2],
        production_function(OUTCOME, "pub fn decide(", "ParliamentDecisionRuleV1"),
        "} } } }", probe[probe.index("use governance::"):],
    ))


class Graph:
    """Translate the acyclic, pure scalar fragment. Every instruction is consumed."""

    def __init__(self, ir: str, name: str):
        result, inputs = SIGS[name]
        definition = re.search(rf"^define [^\n]* @{name}\(.*?^\}}$", ir, re.M | re.S)
        # Locate the requested header, independent of other definitions' order.
        if not definition:
            raise Unsupported(f"missing definition of {name}")
        raw = definition[0].splitlines()
        header = re.fullmatch(
            rf"define noundef range\(i{result} (-?\d+), (-?\d+)\) i{result} @{name}"
            rf"\(([^()]*)\) unnamed_addr (#[0-9]+)(?: personality ptr @rust_eh_personality)?"
            r"(?: !guid ![0-9]+)? \{", raw[0])
        if not header:
            raise Unsupported(f"unsupported header {raw[0]}")
        check_function_attrs(ir, header[4])
        self.lo, self.hi = (int(x) % (2**result) for x in header.groups()[:2])
        if self.lo >= self.hi:
            raise Unsupported("wrapping or empty return range")
        self.width = result
        self.names = {}
        self.widths = {}
        self.args = []
        for arg, width in zip(header[3].split(", "), inputs, strict=True):
            param = re.fullmatch(rf"i{width} noundef ({SSA})", arg)
            if not param:
                raise Unsupported(f"unsupported argument {arg}")
            reg = self.bind(param[1], width)
            self.args.append(reg)
        self.blocks = {}
        block = None
        for line in raw[1:-1]:
            line = line.partition(";")[0].strip()
            if not line:
                continue
            label = re.fullmatch(rf"({LABEL}):", line)
            if label:
                block = label[1]
                if block in self.blocks:
                    raise Unsupported("duplicate block")
                self.blocks[block] = []
            elif block is None:
                raise Unsupported("missing entry")
            else:
                self.blocks[block].append(line)
        self.block_names = {key: f"block{i}" for i, key in enumerate(self.blocks)}
        self.phis = defaultdict(dict)
        self.used_edges = set()
        self.functions = {}
        self.visiting = set()
        self.need = {}
        self.instructions = {}
        self.terms = {}
        for key, lines in self.blocks.items():
            self.parse(key, lines)

    def bind(self, name, width):
        if name in self.names:
            raise Unsupported(f"redefined {name}")
        lean = f"v{len(self.names)}"
        self.names[name] = lean
        self.widths[lean] = width
        return lean

    def value(self, name, width):
        if name in ("true", "false") and width == 1:
            return name
        if re.fullmatch(r"-?\d+", name) and -(2**(width-1)) <= int(name) < 2**width and width != 1:
            return str(int(name) % 2**width)
        reg = self.names.get(name)
        if self.widths.get(reg) != width:
            raise Unsupported(f"unknown or mistyped i{width} operand {name}")
        return reg

    def instruction(self, rhs):
        """Return width, value and sufficient definedness conditions (on the taken path)."""
        if m := re.fullmatch(rf"(add|sub|mul|and|udiv)((?: nuw)?(?: nsw)?) i({WIDTH}) ([^,]+), (.+)", rhs):
            op, flags, ws, x, y = m.groups()
            w = int(ws)
            a, b = self.value(x, w), self.value(y, w)
            if op == "and" and w == 1 and not flags:
                return w, f"{a} && {b}", []
            if w == 1:
                raise Unsupported(rhs)
            sym = {"add": "+", "sub": "-", "mul": "*", "udiv": "/"}.get(op)
            if sym is None or (op == "udiv" and flags):
                raise Unsupported(rhs)
            expr = f"{a} {sym} {b}"
            if op == "udiv":
                return w, expr, [f"{b} ≠ 0"]
            if flags:
                bound = 2**(w-1 if "nsw" in flags else w)
                guards = ([f"{a} < {bound}", f"{b} < {bound}"] if "nsw" in flags else [])
                guards += [f"{b} ≤ {a}" if op == "sub" else f"{expr} < {bound}"]
                return w, expr, guards
            if op == "sub":
                return w, f"if {b} ≤ {a} then {expr} else {2**w} + {a} - {b}", []
            return w, f"({expr}) % {2**w}", []
        if m := re.fullmatch(rf"icmp( samesign)? (eq|ult|ugt|uge) i({WIDTH}) ([^,]+), (.+)", rhs):
            same, op, ws, x, y = m.groups()
            w = int(ws)
            a, b = self.value(x, w), self.value(y, w)
            sym = {"eq": "=", "ult": "<", "ugt": ">", "uge": "≥"}[op]
            return 1, f"decide ({a} {sym} {b})", (
                [f"{a} < {2**(w-1)}", f"{b} < {2**(w-1)}"] if same else [])
        if m := re.fullmatch(rf"zext( nneg)? i({WIDTH}) ({SSA}) to i({WIDTH})", rhs):
            nneg, src, reg, dst = m.groups()
            w = int(src)
            if not 1 < w < int(dst):
                raise Unsupported(rhs)
            a = self.value(reg, w)
            return int(dst), a, [f"{a} < {2**(w-1)}"] if nneg else []
        if m := re.fullmatch(rf"tail call i({WIDTH}) @llvm.umax.i\1\(i\1 ([^,]+), i\1 (.+)\)", rhs):
            w = int(m[1])
            return w, f"max {self.value(m[2], w)} {self.value(m[3], w)}", []
        if m := re.fullmatch(rf"select i1 ({SSA}), i({WIDTH}) ([^,]+), i\2 (.+)", rhs):
            w = int(m[2])
            return w, f"if {self.value(m[1], 1)} then {self.value(m[3], w)} else {self.value(m[4], w)}", []
        raise Unsupported(f"unsupported instruction {rhs}")

    def parse(self, key, lines):
        self.instructions[key] = []
        index = 0
        while index < len(lines):
            match = re.fullmatch(rf"({SSA}) = (.+)", lines[index])
            if not match:
                break
            index += 1
            reg, rhs = match.groups()
            if phi := re.fullmatch(rf"phi i({WIDTH}) (.+)", rhs):
                if self.instructions[key]:
                    raise Unsupported("phi after ordinary instruction")
                w = int(phi[1])
                incoming = {}
                for pair in phi[2].split(" ], [ "):
                    arm = re.fullmatch(rf"([^,]+), %({LABEL})", pair.removeprefix("[ ").removesuffix(" ]"))
                    if not arm or (arm[2] in incoming and incoming[arm[2]] != arm[1]):
                        raise Unsupported(rhs)
                    incoming[arm[2]] = arm[1]
                self.phis[key][self.bind(reg, w)] = incoming
            else:
                w, expr, guards = self.instruction(rhs)
                self.instructions[key].append((self.bind(reg, w), expr, guards))
        self.terms[key] = " ".join(lines[index:])

    def edge(self, source, target):
        self.build(target)
        self.used_edges.add((source, target))
        args = []
        for reg in self.need[target]:
            if incoming := self.phis[target].get(reg):
                if source not in incoming:
                    raise Unsupported("missing phi edge")
                args.append(self.value(incoming[source], self.widths[reg]))
            else:
                args.append(reg)
        return " ".join([self.block_names[target], *args])

    def terminator(self, key):
        term = self.terms[key]
        if m := re.fullmatch(rf"ret i{self.width} (.+)", term):
            v = self.value(m[1], self.width)
            return f"if {self.lo} ≤ {v} ∧ {v} < {self.hi} then some {v} else none"
        if m := re.fullmatch(rf"br label %({LABEL})", term):
            return self.edge(key, m[1])
        if m := re.fullmatch(rf"br i1 ({SSA}), label %({LABEL}), label %({LABEL})", term):
            return f"if {self.value(m[1], 1)} then {self.edge(key, m[2])} else {self.edge(key, m[3])}"
        if m := re.fullmatch(rf"switch i({WIDTH}) ({SSA}), label %({LABEL}) \[ (.+) \]", term):
            w = int(m[1])
            v = self.value(m[2], w)
            rest = self.edge(key, m[3])
            cases = defaultdict(list)
            seen = set()
            for arm in re.finditer(rf"i{w} (\d+), label %({LABEL})(?: |$)", m[4]):
                num = int(arm[1])
                if num >= 2**w or num in seen:
                    raise Unsupported(term)
                cases[arm[2]].append(num)
                seen.add(num)
            if re.sub(rf"i{w} \d+, label %{LABEL}(?: |$)", "", m[4]) or not seen:
                raise Unsupported(term)
            for target, nums in reversed(cases.items()):
                if sorted(nums) != list(range(min(nums), max(nums)+1)):
                    raise Unsupported("non-contiguous switch cases")
                test = f"{v} = {nums[0]}" if len(nums) == 1 else f"{min(nums)} ≤ {v} ∧ {v} ≤ {max(nums)}"
                rest = f"if {test} then {self.edge(key, target)} else {rest}"
            return rest
        raise Unsupported(f"unsupported terminator {term}")

    def build(self, key):
        if key in self.functions:
            return
        if key not in self.blocks or key in self.visiting:
            raise Unsupported("missing block or cycle")
        self.visiting.add(key)
        last = self.terminator(key)
        lets = []
        guards = []
        locals_ = set()
        for reg, expr, conditions in self.instructions[key]:
            lets.append(f"let {reg} : {self.lean_type(reg)} := {expr}")
            guards += conditions
            locals_.add(reg)
        if guards:
            last = f"if {' ∧ '.join(guards)} then ({last}) else none"
        body = [*lets, last]
        free = set(re.findall(r"\bv\d+\b", " ".join(body))) - locals_
        args = self.need[key] = sorted(free, key=lambda v: int(v[1:]))
        pars = " ".join(f"({reg} : {self.lean_type(reg)})" for reg in args)
        self.functions[key] = [f"  let {self.block_names[key]} {pars} : Option Nat :=", *["    "+x for x in body]]
        self.visiting.remove(key)

    def lean_type(self, reg):
        return "Bool" if self.widths[reg] == 1 else "Nat"

    def lean(self, name):
        self.build("start")
        if self.blocks.keys() != self.functions.keys():
            raise Unsupported("unreachable block")
        for key, phis in self.phis.items():
            for incoming in phis.values():
                if set(incoming) != {source for source, target in self.used_edges if target == key}:
                    raise Unsupported("phi predecessor set differs from CFG")
        if not set(self.need["start"]).issubset(self.args):
            raise Unsupported("unbound entry arguments")
        head = f"def {name} ({' '.join(self.args)} : Nat) : Option Nat :="
        defs = [line for body in self.functions.values() for line in body]
        checks = " ∧ ".join(f"{v} < {2**self.widths[v]}" for v in self.args)
        start = " ".join([self.block_names["start"], *self.need["start"]])
        return "\n".join([head, *defs, f"  if {checks} then {start} else none"])


def generate() -> str:
    expected = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    version = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    if f"release: {expected}" not in version.splitlines():
        raise Unsupported(f"expected rustc {expected}")
    source = rust_source()
    outputs = []
    for checked in (False, True):
        ir = compile_ir(source, checked)
        outputs.append("\n\n".join(Graph(ir, fn).lean(lean) for fn, lean in
                                   (("ballot", "decisionIR"), ("ballot_quorum", "quorumIR"))))
    if outputs[0] != outputs[1]:
        raise Unsupported("checked and unchecked IR translate to different programs")
    return (f"import Std\n\n/-! Generated by scripts/formal/parliament_ballot_ir.py with rustc {expected}. -/\n\n"
            f"-- Rust: {OUTCOME}::pub fn decide(\n-- Rust: {TYPES}::pub const fn parliament_quorum_seats_v1(\n"
            f"\nnamespace ParliamentUpgrade.BallotRust\n\n{outputs[0]}\n\nend ParliamentUpgrade.BallotRust\n")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    expected = generate()
    if args.write:
        OUTPUT.write_text(expected)
    elif not OUTPUT.exists() or OUTPUT.read_text() != expected:
        parser.exit(1, "Stale ballot IR. Run --write and recheck BallotRefinement.\n")
    print("Verified the Rust jury decision and quorum IR with both overflow modes.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
