"""Lower on_block_applied up to its first applied-watermark store.

The normal-return projection uses rustc's actual field layouts and control edges.
Hashing, equality, Option and checked u64 operations have their usual value
semantics. The configuration planner supplies its result. On success we stop
at the write, before the subsequent window installation and callbacks.
"""

import re

from isi_catalog import ROOT
from sumeragi_commit_height_ir import LOCAL, MOVE, NORMAL, ROUND, switch
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledAppliedProgram.lean"
SIGNATURE = "(_1: &mut Core, _2: u64, _3: Hash32, _4: BlockHeader, _5: AppliedConfig) -> ()"
LOCATION = r"\{closure@" + re.escape(ROUND) + r":\d+:\d+: \d+:\d+\}"


def previous_hash(mir, item):
    """Check that is_some_and compares tuple field zero with the very hash it captured."""
    sites = set(re.findall(r"is_some_and::<(" + LOCATION + r")>", item))
    if len(sites) != 1:
        raise Unsupported("ambiguous previous-tip closure")
    site = sites.pop()
    closure = method(mir, ROUND, "on_block_applied::{closure#0}",
                     f"(_1: {site}, _2: (Hash32, Hash32)) -> bool")
    graph = blocks(closure)
    pattern = (r"(_\d+) = copy \(_2\.0: types::Hash32\);\n(_\d+) = &\1;\n"
               r"(_\d+) = no_retag copy \(_1\.0: &types::Hash32\);\n"
               r"_0 = <Hash32 as PartialEq>::eq\(move \2, copy \3\)" + NORMAL)
    match = re.fullmatch(pattern, "\n".join(graph["bb0"]))
    if not match or graph.get(match[4]) != ["return;"]:
        raise Unsupported("unexpected previous hash comparison")
    return site


def after_halt(graph, block, seen=frozenset()):
    """Every normal continuation from halt may only drop the inputs and return."""
    if block not in graph or block in seen or len(graph[block]) != 1:
        raise Unsupported("unexpected normal continuation from DriverAnomaly")
    end, = graph[block]
    if end == "return;":
        return
    edge = re.fullmatch(r"goto -> (bb\d+);", end) or re.fullmatch(r"drop\(_[45]\)" + NORMAL, end)
    if edge:
        after_halt(graph, edge[1], seen | {block})
        return
    if end.startswith("switchInt("):
        for target in set(switch(end)[1].values()):
            after_halt(graph, target, seen | {block})
        return
    raise Unsupported("operation after DriverAnomaly")


def lower(mir):
    item = method(mir, ROUND, "on_block_applied", SIGNATURE)
    graph = blocks(item)
    site = previous_hash(mir, item)
    core, tip, header = (fields(mir, typ) for typ in ("Core", "Tip", "BlockHeader"))
    t = f"((*_1).{core['tip']}: machine::Tip)"
    state = f"((*_1).{core['applied']}: u64)"
    loads = {
        f"copy ({t}.{tip['height']}: u64)": ("height", "s.tip.height"),
        f"&({t}.{tip['block_hash']}: types::Hash32)": ("hash", "s.tip.hash"),
        f"copy ({t}.{tip['prev']}: std::option::Option<(types::Hash32, types::Hash32)>)": ("prev", "s.tip.previous"),
        f"copy {state}": ("height", "s.applied"),
        f"copy (_4.{header['height']}: u64)": ("height", "hd.height e.header"),
        f"no_retag copy ((*_1).{core['crypto']}: std::boxed::Box<dyn crypto::Crypto>)": ("cryptoBox", ""),
        "&_4": ("header", ""), "&(*_1)": ("core", ""),
        "const false": ("bool", "false"), "const true": ("bool", "true"),
        "HaltReason::DriverAnomaly": ("reason", ""),
    }

    def visit(name, registers, seen, committed_phase):
        if name in seen or name not in graph:
            raise Unsupported("cycle or missing block in applied guard")
        regs = dict(registers)
        seen = seen | {name}

        def get(local, typ):
            if regs.get(local, (None,))[0] != typ:
                raise Unsupported(f"unexpected {local} binding, expected {typ}")
            return regs[local][1]

        def next_block(target):
            return visit(target, regs, seen, committed_phase)

        if committed_phase and name == common:
            return get(committed, "bool")
        for line in graph[name]:
            # The success observation ends precisely at the first mutation. The
            # Option::Some payload and the value moved to it must still be live.
            if line == state + " = copy _2;":
                if get("_2", "height") != "e.height" or not any(v[0] == "updates" for v in regs.values()):
                    raise Unsupported("watermark write without extracted successful updates")
                return "some (e.height, xs)"
            lhs = re.fullmatch(LOCAL + r" = (.+);", line)
            if lhs and int(lhs[1][1:]) in range(1, 6):
                raise Unsupported("modified applied-event argument")
            if lhs and lhs[2] in loads:
                regs[lhs[1]] = loads[lhs[2]]
                continue
            if lhs:
                dst, op = lhs.groups()
                copy = re.fullmatch(r"(?:copy |move |&)" + LOCAL, op)
                if copy and copy[1] in regs:
                    regs[dst] = regs[copy[1]]
                    continue
                some = re.fullmatch(r"std::option::Option::<u64>::Some\(" + MOVE + r"\)", op)
                if some:
                    regs[dst] = "optHeight", "some " + get(some[1], "height")
                    continue
                eq = re.fullmatch(r"(Eq|Ne)\(" + MOVE + ", " + MOVE + r"\)", op)
                if eq:
                    symbol = "==" if eq[1] == "Eq" else "!="
                    regs[dst] = "bool", f"({get(eq[2], 'height')} {symbol} {get(eq[3], 'height')})"
                    continue
                pointer = re.fullmatch(r"copy \(" + LOCAL + r"\.0: std::ptr::Unique<dyn crypto::Crypto>\) as "
                                       r"\*const dyn crypto::Crypto \(BoxDerefTransmute\)", op)
                if pointer:
                    get(pointer[1], "cryptoBox")
                    regs[dst] = "cryptoPtr", ""
                    continue
                borrow = re.fullmatch(r"&\(\*" + LOCAL + r"\)", op)
                if borrow:
                    get(borrow[1], "cryptoPtr")
                    regs[dst] = "crypto", ""
                    continue
                capture = re.fullmatch(re.escape(site) + r" \{ bh: move " + LOCAL + r" \}", op)
                if capture:
                    regs[dst] = "closure", get(capture[1], "hash")
                    continue
                discr = re.fullmatch(r"discriminant\(" + LOCAL + r"\)", op)
                if discr:
                    get(discr[1], "planner")
                    regs[dst] = "tag", discr[1]
                    continue
                payload = re.fullmatch(r"move \(\(" + LOCAL + r" as Some\)\.0: "
                                       r"std::vec::Vec<\(u64, types::ConfigSlot\)>\)", op)
                if payload:
                    get(payload[1], "plannerSome")
                    regs[dst] = "updates", "xs"
                    continue
            call = re.fullmatch(LOCAL + r" = (.+)\(([^()]*)\)" + NORMAL, line)
            if call:
                dst, fn, args, edge = call.groups()
                args = re.sub(r"\b(?:move|copy) ", "", args).split(", ")
                if fn in ("core::num::<impl u64>::checked_add", "core::num::<impl u64>::checked_sub"):
                    if len(args) != 2 or args[1] != "const 1_u64":
                        raise Unsupported("unexpected height stride")
                    a = get(args[0], "height")
                    result = "previousHeight " + a if fn.endswith("sub") else "ahead " + a + " 1"
                    regs[dst] = "optHeight", result
                elif fn in ("<Hash32 as PartialEq>::eq", "<std::option::Option<u64> as PartialEq>::eq"):
                    typ = "hash" if "Hash32" in fn else "optHeight"
                    a, b = (get(arg, typ) for arg in args)
                    regs[dst] = "bool", f"({a} == {b})"
                elif fn == f"std::option::Option::<(Hash32, Hash32)>::is_some_and::<{site}>":
                    a, b = args
                    regs[dst] = "bool", f"({get(a, 'prev')} == some {get(b, 'closure')})"
                elif fn == "BlockHeader::hash":
                    a, b = args
                    get(a, "header")
                    get(b, "crypto")
                    regs[dst] = "hash", "hd.hash e.header"
                elif fn == "Core::halt" and args[0] == "_1" and len(args) == 2:
                    get(args[1], "reason")
                    after_halt(graph, edge)
                    return "none"
                elif fn == "round::<impl Core>::applied_config_updates" and len(args) == 4:
                    a, b, c, d = args
                    get(a, "core")
                    get(c, "header")
                    get(d, "config")
                    if get(b, "height") != "e.height" or any(v[0].startswith("planner") for v in regs.values()):
                        raise Unsupported("planner reentry or wrong height")
                    regs[dst] = "planner", ""
                else:
                    raise Unsupported(f"unknown applied call: {line}")
                return next_block(edge)
            if line.startswith("switchInt("):
                var, edges = switch(line)
                if regs.get(var, (None,))[0] == "tag":
                    if set(edges) != {"0", "1", "otherwise"} or graph.get(edges["otherwise"]) != ["unreachable;"]:
                        raise Unsupported("invalid planner Option discriminant")
                    no = next_block(edges["0"])
                    # Only the register that supplied this tag may be opened as Some.
                    source = get(var, "tag")
                    get(source, "planner")
                    regs[source] = "plannerSome", ""
                    yes = next_block(edges["1"])
                    return f"(match config with | none => {no} | some xs => {yes})"
                test = get(var, "bool")
                if set(edges) != {"0", "otherwise"}:
                    raise Unsupported("unexpected Bool switch")
                yes, no = (next_block(edges[k]) for k in ("otherwise", "0"))
                if test in {"false", "true"}:
                    return yes if test == "true" else no
                yes, no = (branch.replace("\n", "\n  ") for branch in (yes, no))
                return f"if {test} then\n  {yes}\nelse\n  {no}"
            jump = re.fullmatch(r"goto -> (bb\d+);", line)
            if jump:
                return next_block(jump[1])
            raise Unsupported(f"unknown applied MIR: {line}")
        raise Unsupported("unterminated applied block")

    starts = [n for n, lines in graph.items() if any("core::num::<impl u64>::checked_add(" in line for line in lines)]
    locals_ = re.findall(r"debug committed => (_\d+);", item)
    if len(starts) != 1 or len(locals_) != 1:
        raise Unsupported("cannot identify the commitment join")
    common, committed = starts[0], locals_[0]
    initial = {"_2": ("height", "e.height"), "_3": ("hash", "e.blockHash"), "_5": ("config", "")}
    before = visit("bb0", initial, frozenset(), True)
    after = visit(common, {**initial, committed: ("bool", "tipMatches s e")}, frozenset(), False)
    return before, after


def generate(mir):
    before, after = lower(mir)
    before, after = (term.replace("\n", "\n  ") for term in (before, after))
    return f"""import Sumeragi.AppliedNotice

/-! Generated from the production on_block_applied MIR. -/
namespace Sumeragi.CompiledApplied

open AppliedNotice

def tipMatches (s : State) (e : Event) : Bool :=
  {before}

def watermark {{α : Type}} (s : State) (hd : Headers) (e : Event)
    (config : Option α) : Option (UInt64 × α) :=
  {after}

end Sumeragi.CompiledApplied
"""
