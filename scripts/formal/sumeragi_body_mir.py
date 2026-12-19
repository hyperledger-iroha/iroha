"""Follow normal on_body/put_body control flow up to the flush in after_body.

wanted_body_hash supplies an optional authenticated key. On Some, keep the
original body, key and Core receiver live across all three calls. Container
operations and custody cloning have their sequential value semantics.
"""

import re

from isi_catalog import ROOT
from sumeragi_commit_height_ir import LOCAL, NORMAL, switch
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledBodyProgram.lean"
SYNC = "crates/iroha_sumeragi/src/machine/sync.rs"
PROPOSAL = "crates/iroha_sumeragi/src/machine/proposal.rs"
BODY = "availability::artifact::custody::AvailableBody"
AFTER = "machine::sync::<impl Core>::after_body"
PUT = "proposal::<impl Core>::put_body"
WANTED = "machine::sync::<impl Core>::wanted_body_hash"


def execute(graph, args, loads, calls, accepted):
    """Track original operands and the ordered effects on one selected normal path."""
    regs = dict(args)
    effects = []
    seen = set()
    block = "bb0"
    while block in graph and block not in seen:
        seen.add(block)
        for line in graph[block]:
            if line == "return;":
                return effects
            if line.startswith("switchInt("):
                local, edges = switch(line)
                if local not in regs or type(regs[local]) is not bool:
                    raise Unsupported("undefined body decision")
                value = regs[local]
                if set(edges) == {"0", "otherwise"}:
                    block = edges["otherwise" if value else "0"]
                elif set(edges) == {"0", "1", "otherwise"} and graph.get(edges["otherwise"]) == ["unreachable;"]:
                    block = edges[str(int(value))]
                else:
                    raise Unsupported("malformed body switch")
                break
            jump = re.fullmatch(r"goto -> (bb\d+);", line)
            if jump:
                block = jump[1]
                break
            drop = re.fullmatch(r"drop\(" + LOCAL + r"\)" + NORMAL, line)
            if drop and regs.get(drop[1]) in {"body", "oldWant", "oldBody"}:
                block = drop[2]
                break
            call = re.fullmatch(LOCAL + r" = ([^()]+)\(([^()]*)\)" + NORMAL, line)
            if call:
                operands = []
                for arg in call[3].split(", "):
                    var = re.fullmatch(r"(?:move|copy) " + LOCAL, arg)
                    if not var or var[1] not in regs:
                        raise Unsupported("unknown body call argument")
                    operands.append(regs[var[1]])
                spec = calls.get(call[2])
                if not spec or operands != spec[0] or call[1] in args:
                    raise Unsupported(f"unexpected body call: {line}")
                regs[call[1]] = spec[1]
                effects.extend(spec[2])
                block = call[4]
                break
            binding = re.fullmatch(LOCAL + r" = (.+);", line)
            if not binding or binding[1] in args:
                raise Unsupported(f"unsupported body write: {line}")
            dst, expr = binding.groups()
            alias = re.fullmatch(r"(?:&|copy |move )" + LOCAL, expr)
            tag = re.fullmatch(r"discriminant\(" + LOCAL + r"\)", expr)
            key = re.fullmatch(r"copy \(\(" + LOCAL + r" as Some\)\.0: types::Hash32\)", expr)
            store = re.fullmatch(r"Action::StoreBody \{ block: move " + LOCAL + r" \}", expr)
            if expr in loads:
                regs[dst] = loads[expr]
            elif alias and alias[1] in regs:
                regs[dst] = regs[alias[1]]
            elif tag and regs.get(tag[1]) == "decision":
                regs[dst] = accepted
            elif accepted and key and regs.get(key[1]) == "decision":
                regs[dst] = "key"
            elif store and regs.get(store[1]) == "body":
                regs[dst] = "storeAction"
            else:
                raise Unsupported(f"unknown body operand: {line}")
        else:
            raise Unsupported("unterminated body block")
    raise Unsupported("invalid edge or cycle before delayed flush")


def programs(mir):
    put = blocks(method(mir, PROPOSAL, "put_body", "(_1: &mut Core, _2: Hash32, _3: AvailableBody) -> ()"))
    receive = blocks(method(mir, SYNC, "on_body", "(_1: &mut Core, _2: AvailableBody) -> ()"))
    after = blocks(method(mir, SYNC, "after_body", "(_1: &mut Core, _2: Hash32) -> ()"))
    flush = LOCAL + r" = round::<impl Core>::flush_pending_apply\(copy _1\)" + NORMAL
    if len(after["bb0"]) != 1 or not re.fullmatch(flush, after["bb0"][0]):
        raise Unsupported("after_body must call flush first on the same Core")
    layout = fields(mir, "Core")
    table = f"((*_1).{layout['blocks']}: std::collections::BTreeMap<types::Hash32, {BODY}>)"
    loads = {"const true": True, "const false": False, "&(*_1)": "core",
             "&" + table: "blocks", "&mut " + table: "blocks",
             f"&mut ((*_1).{layout['wants']}: std::collections::BTreeMap<types::Hash32, machine::Want>)": "wants",
             f"&mut ((*_1).{layout['out']}: std::vec::Vec<api::Action>)": "out"}
    rows = []
    for accepted in (False, True):
        for held in (False, True):
            ops = execute(put, {"_1": "core", "_2": "key", "_3": "body"}, loads, {
                "BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>": (["blocks", "key"], held, ["contains"]),
                "<AvailableBody as Clone>::clone": (["body"], "body", []),
                "std::vec::Vec::<Action>::push": (["out", "storeAction"], "unit", ["store"]),
                "BTreeMap::<Hash32, Want>::remove::<Hash32>": (["wants", "key"], "oldWant", ["removeWant"]),
                "BTreeMap::<Hash32, AvailableBody>::insert": (["blocks", "key", "body"], "oldBody", ["insert"]),
            }, accepted)
            # This specialization samples the pre-insertion map once. A later
            # lookup would observe a different store and needs a new lowering.
            if ops.count("contains") != 1 or ops[0] != "contains":
                raise Unsupported("body membership must be read once before any mutation")
            trace = execute(receive, {"_1": "core", "_2": "body"}, loads, {
                WANTED: (["core", "body"], "decision", ["check"]),
                PUT: (["core", "key", "body"], "unit", ["put", *ops[1:]]),
                AFTER: (["core", "key"], "unit", ["flush"]),
            }, accepted)
            if trace[:1] != ["check"] or "check" in trace[1:] or trace.count("put") > 1:
                raise Unsupported("repeated body admission or insertion")
            if "flush" in trace and trace.index("flush") != len(trace) - 1:
                raise Unsupported("work after the observed flush")
            rows.append((accepted, held, [op for op in trace[1:] if op != "put"]))
    return rows


def generate(mir):
    rows = [f"  | {str(a).lower()}, {str(h).lower()} => [{', '.join('.' + op for op in ops)}]"
            for a, h, ops in programs(mir)]
    return ("import Sumeragi.DelayedApply\n\n"
            "/-! Generated from the production on_body, put_body and after_body MIR. -/\n"
            "namespace Sumeragi.CompiledBody\n\n"
            "inductive Op where | store | removeWant | insert | flush\n  deriving DecidableEq, Repr\n\n"
            "def operations : Bool → Bool → List Op\n" + "\n".join(rows) +
            "\n\nend Sumeragi.CompiledBody\n")
