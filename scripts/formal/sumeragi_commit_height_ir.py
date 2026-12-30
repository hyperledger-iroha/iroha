"""Translate the production commit_height entry path and original-QC call site from MIR.

The observation is normal execution up to the first direct install_commit(self, input).
Verification and calls made by the accepted branch are external, normally returning
operations. The successor graph checks that every normal return path through broadcast
and metrics passes that site. Panic, divergence and the internals of callees are outside
this projection.
"""

from __future__ import annotations

import re

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCommitHeightProgram.lean"
MACHINE = "crates/iroha_sumeragi/src/machine/mod.rs"
ROUND = "crates/iroha_sumeragi/src/machine/round.rs"
MESSAGE = "crates/iroha_sumeragi/src/message.rs"
ROUTES = {"Formed": "formed", "Qc": "qc", "ParentQc": "parentQC", "Status": "status", "Sync": "sync"}
LOCAL = r"(_\d+)"
BLOCK = r"(bb\d+)"
MOVE = r"(?:move|copy) " + LOCAL
NORMAL = r" -> \[return: " + BLOCK + r", unwind(?:: bb\d+| continue| unreachable)\];"


def variants(path: str, item: str, expected: set[str]) -> list[str]:
    """Only accept ordinary fieldless enums with consecutive implicit Rust discriminants."""
    source = mask_rust_comments(rust_item(path + "::" + item)[2])
    match = re.fullmatch(re.escape(item) + r"\s*\{([\w\s,]+)\}\s*", source.strip())
    if not match:
        raise Unsupported(f"unsupported {item} discriminant layout")
    names = [s.strip() for s in match[1].strip().removesuffix(",").split(",")]
    if len(names) != len(expected) or set(names) != expected:
        raise Unsupported(f"unexpected variants for {item}")
    return names


def switch(line: str) -> tuple[str, dict[str, str]]:
    match = re.fullmatch(r"switchInt\(" + MOVE + r"\) -> \[(.+)\];", line)
    if not match:
        raise Unsupported(f"invalid MIR switch: {line}")
    edges = {}
    for arm in match[2].split(", "):
        branch = re.fullmatch(r"(\d+|otherwise): " + BLOCK, arm)
        if not branch or branch[1] in edges:
            raise Unsupported(f"duplicate or malformed switch arm: {arm}")
        edges[branch[1]] = branch[2]
    if "otherwise" not in edges:
        raise Unsupported("switch without a default")
    return match[1], edges


def trusted(graph: dict[str, list[str]], index: int) -> bool:
    """Execute the discriminant match in the production Via::trusted for one legal tag."""
    values: dict[str, int | bool] = {}
    name = "bb0"
    seen = set()
    while name in graph and name not in seen:
        seen.add(name)
        for line in graph[name][:-1]:
            constant = re.fullmatch(LOCAL + r" = const (true|false);", line)
            discr = re.fullmatch(LOCAL + r" = discriminant\(_1\);", line)
            if constant:
                values[constant[1]] = constant[2] == "true"
            elif discr:
                values[discr[1]] = index
            else:
                raise Unsupported(f"unsupported trusted assignment: {line}")
        end = graph[name][-1]
        if end == "return;" and type(values.get("_0")) is bool:
            return values["_0"]
        jump = re.fullmatch(r"goto -> " + BLOCK + ";", end)
        if jump:
            name = jump[1]
        else:
            var, edges = switch(end)
            if var not in values:
                raise Unsupported("undefined discriminant or boolean")
            name = edges.get(str(int(values[var])), edges["otherwise"])
    raise Unsupported("missing block or a cycle in the trust decision")


def successor_blocks(end: str) -> list[str]:
    """Normal control-flow successors, including the success edge of checked operations."""
    if end.startswith("switchInt("):
        return list(switch(end)[1].values())
    target = re.fullmatch(r"goto -> " + BLOCK + ";", end)
    if target:
        return [target[1]]
    target = re.fullmatch(r".+ -> \[(?:return|success): " + BLOCK +
                          r", unwind(?:\: bb\d+| continue| unreachable)\];", end)
    if target:
        return [target[1]]
    raise Unsupported(f"unrecognized MIR terminator: {end}")


def install_corridor(graph: dict[str, list[str]]) -> str:
    """Identify the accepted path and check it cannot return around the original-QC call."""
    starts = [name for name, lines in graph.items() if
              re.fullmatch(LOCAL + r" = <Via as PartialEq>::eq\(" + MOVE + ", " + MOVE + r"\)" + NORMAL,
                           lines[-1])]
    installs = [name for name, lines in graph.items()
                if any("round::<impl Core>::install_commit(" in line for line in lines)]
    if len(starts) != 1 or len(installs) != 1:
        raise Unsupported("ambiguous commit continuation or install call")
    start, install = starts[0], installs[0]
    body = graph[install]
    site = re.fullmatch(LOCAL + r" = round::<impl Core>::install_commit\(copy _1, move " + LOCAL +
                        r"\)" + NORMAL, body[-1])
    if not site or len(body) < 2 or body[-2] != site[2] + " = move _2;":
        raise Unsupported("install_commit must receive the original receiver and QC")
    safe = set()
    reached = False

    def check(name: str, ancestors: set[str]) -> None:
        nonlocal reached
        if name in safe:
            return
        if name not in graph or name in ancestors:
            raise Unsupported("missing or cyclic path before install")
        lines = graph[name]
        for line in (lines[:-2] if name == install else lines):
            lhs = line.partition(" = ")[0]
            changes_input = " = " in line and re.search(r"(?<![\w])_(?:1|2)\b", lhs)
            borrows_input = re.search(r"&mut [^;]*?\b_2\b|&mut _1\b|\bmove _2\b", line)
            if "verify_qc_cached(" in line or changes_input or borrows_input:
                raise Unsupported("changed original QC, receiver or verification trace before install")
        if name == install:
            reached = True
        elif lines[-1] != "unreachable;":
            for target in successor_blocks(lines[-1]):
                check(target, ancestors | {name})
        safe.add(name)

    check(start, set())
    if not reached:
        raise Unsupported("accepted continuation cannot reach install")
    return start


def promoted_kind(mir: str, item: str) -> tuple[str, str]:
    """Read the actual promoted VoteKind reference and verify discriminant equality."""
    owner = item.split("(", 1)[0].removeprefix("fn ")
    hits = list(re.finditer(r"^const " + re.escape(owner) + r"::promoted\[(\d+)\]: &VoteKind = \{$", mir, re.M))
    if len(hits) != 1:
        raise Unsupported("missing or ambiguous promoted VoteKind reference")
    item = mir[hits[0].start():mir.index("\n}", hits[0].end()) + 2]
    graph = blocks(item)
    const = re.fullmatch(LOCAL + r" = VoteKind::(Prepare|Commit);", graph["bb0"][0])
    if not const or graph != {"bb0": [const[0], f"_0 = &{const[1]};", "return;"]}:
        raise Unsupported("unsupported promoted VoteKind")
    eq = method(mir, MESSAGE, "eq", "(_1: &VoteKind, _2: &VoteKind) -> bool")
    if blocks(eq) != {"bb0": ["_3 = discriminant((*_1));", "_4 = discriminant((*_2));",
                              "_0 = Eq(copy _3, copy _4);", "return;"]}:
        raise Unsupported("VoteKind equality differs from discriminant equality")
    if re.search(r"^fn [^\n]*::ne\(_1: &VoteKind, _2: &VoteKind\)", mir, re.M):
        raise Unsupported("custom VoteKind inequality")
    return hits[0][1], const[2].lower()


def guard_program(graph, start, core, qc, promoted, kind):
    """Lift each reachable entry instruction to Lean, retaining verifier invocation."""
    def visit(name, regs, checked, path):
        if name in path or name not in graph:
            raise Unsupported("invalid normal edge in commit_height")
        if name == start:
            return f"({str(checked).lower()}, true)"
        regs = dict(regs)
        path = path | {name}
        for line in graph[name][:-1]:
            assignment = re.fullmatch(LOCAL + r" = (.+);", line)
            if not assignment:
                raise Unsupported(f"unknown commit guard operation: {line}")
            dst, expr = assignment.groups()
            if dst in {"_1", "_2", "_3"}:
                raise Unsupported("modified commit argument")
            loads = {
                f"copy ((*_1).{core['awaiting']}: bool)": ("bool", "awaiting"),
                f"copy ((*_1).{core['height']}: u64)": ("word", "height"),
                f"copy (_2.{qc['height']}: u64)": ("word", "qcHeight"),
                f"&(_2.{qc['kind']}: message::VoteKind)": ("kind", "phase"),
                f"const machine::round::<impl machine::Core>::commit_height::promoted[{promoted}]":
                    ("kind", "." + kind),
                "&_2": ("refQc", "original"), "const true": ("bool", "true"), "const false": ("bool", "false"),
            }
            if checked and "(*_1)" in expr:
                raise Unsupported("Core field observed again after mutable verifier call")
            if expr in loads:
                regs[dst] = loads[expr]
                continue
            comparison = re.fullmatch(r"(Ne|Eq)\(" + MOVE + ", " + MOVE + r"\)", expr)
            if comparison:
                op, left, right = comparison.groups()
                if regs.get(left, (None,))[0] == regs.get(right, (None,))[0] == "word":
                    symbol = "!=" if op == "Ne" else "=="
                    regs[dst] = "bool", f"({regs[left][1]} {symbol} {regs[right][1]})"
                    continue
            raise Unsupported(f"unknown commit guard assignment: {line}")
        end = graph[name][-1]
        if end.startswith("switchInt("):
            var, edges = switch(end)
            if set(edges) != {"0", "otherwise"} or regs.get(var, (None,))[0] != "bool":
                raise Unsupported("nonboolean commit guard")
            test = regs[var][1]
            if test in {"true", "false"}:
                return visit(edges["otherwise" if test == "true" else "0"], regs, checked, path)
            yes = visit(edges["otherwise"], regs, checked, path)
            no = visit(edges["0"], regs, checked, path)
            yes = yes.replace("\n", "\n  ")
            no = no.replace("\n", "\n  ")
            return f"if {test} then\n  {yes}\nelse\n  {no}"
        jump = re.fullmatch(r"goto -> " + BLOCK + ";", end) or re.fullmatch(r"drop\(_2\)" + NORMAL, end)
        if jump:
            return visit(jump[1], regs, checked, path)
        if end == "return;":
            return f"({str(checked).lower()}, false)"
        eq = re.fullmatch(LOCAL + r" = <VoteKind as PartialEq>::(ne|eq)\(" + MOVE + ", " + MOVE + r"\)" + NORMAL, end)
        if eq and regs.get(eq[3], (None,))[0] == regs.get(eq[4], (None,))[0] == "kind":
            symbol = "!=" if eq[2] == "ne" else "=="
            regs[eq[1]] = "bool", f"({regs[eq[3]][1]} {symbol} {regs[eq[4]][1]})"
            return visit(eq[5], regs, checked, path)
        via = re.fullmatch(LOCAL + r" = Via::trusted\(copy _3\)" + NORMAL, end)
        if via:
            regs[via[1]] = "bool", "trusted via"
            return visit(via[2], regs, checked, path)
        call = re.fullmatch(LOCAL + r" = Core::verify_qc_cached\(copy _1, " + MOVE + r"\)" + NORMAL, end)
        if call and regs.get(call[2]) == ("refQc", "original") and not checked:
            regs[call[1]] = "bool", "verified"
            return visit(call[3], regs, True, path)
        raise Unsupported(f"unsupported commit guard terminator: {end}")

    return visit("bb0", {}, False, set())


def generate(mir: str) -> str:
    via = method(mir, MACHINE, "trusted", "(_1: Via) -> bool")
    item = method(mir, ROUND, "commit_height", "(_1: &mut Core, _2: Qc, _3: Via) -> ()")
    graph = blocks(item)
    start = install_corridor(graph)
    promoted, phase = promoted_kind(mir, item)
    order = variants(MACHINE, "enum Via", set(ROUTES))
    variants(MESSAGE, "pub enum VoteKind", {"Prepare", "Commit"})
    routes = "\n".join(f"  | .{ROUTES[name]} => {str(trusted(blocks(via), i)).lower()}"
                       for i, name in enumerate(order))
    program = guard_program(graph, start, fields(mir, "Core"), fields(mir, "Qc"), promoted, phase)
    return ('import Sumeragi.CommitInstall\n\n'
            '/-! Generated from production rustc MIR by sumeragi_commit_height_ir.py. -/\n'
            'namespace Sumeragi.CompiledCommitHeight\n\n'
            'def trusted : CommitInstall.Via → Bool\n' + routes + '\n\n'
            '/-- Pair of direct cached-verifier invocation and original-QC installation. -/\n'
            'def run (awaiting : Bool) (phase : VotePool.Kind) (qcHeight height : UInt64)\n'
            '    (via : CommitInstall.Via) (verified : Bool) : Bool × Bool :=\n'
            '  ' + program.replace('\n', '\n  ') + '\n\nend Sumeragi.CompiledCommitHeight\n')
