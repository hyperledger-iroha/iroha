"""Lower the normal CFG of Core::install_commit on each execution and body-presence case.

Heap access is restricted to named Core projections. Hash equality, admission.result,
QC clone, signer_keys, collection operations, want and flush have value/call semantics
at this boundary. Allocation failure and unwinding are outside the normal CFG.
"""

import re

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_commit_height_ir import MACHINE, ROUND, switch
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledInstallProgram.lean"
TIP = {"height": "height", "block_hash": "value.blockHash", "result": "value.result",
       "commit_qc": "commitQC", "exec_ok": "execOk", "exec_req": "execReq",
       "prev": "prev", "prev_qc": "prevQC"}
QC = {"height": "fields.height", "block_hash": "fields.value.blockHash", "result": "fields.value.result"}
CASES = {"None": "none", "Pending": "some (.pending request)", "Valid": "some (.valid result)",
         "Invalid": "some .invalid", "RetryAt": "some .retry"}
CALL = re.compile(r"(_\d+) = (.+?)\((.*)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];")
DROP = re.compile(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];")


def require(condition, detail):
    if not condition:
        raise Unsupported(f"unsupported install_commit MIR: {detail}")


def execution_tags(source):
    """Read implicit enum discriminants, rejecting new cases or conditional layouts."""
    match = re.fullmatch(r"enum ExecState\s*\{(.*)\}", mask_rust_comments(source).strip(), re.S)
    require(match, "ExecState declaration")
    tags = {}
    rest = match[1].strip()
    while rest:
        arm = re.match(r"(\w+)\s*(?:\{(?:\s*\w+:\s*[\w:]+\s*,)*\s*\})?\s*,", rest)
        require(arm and arm[1] not in tags, "ExecState variant")
        tags[arm[1]] = len(tags)
        rest = rest[arm.end():].strip()
    require(set(tags) == CASES.keys() - {"None"}, tags)
    return tags


class Path:
    """Symbolic values and projected effects for one feasible acyclic path."""

    def __init__(self, layout, tags, case, present):
        self.layout = layout
        self.tags = tags
        self.case = case
        self.present = present
        self.local = {"_1": "@core", "_2": "qc"}
        self.tip = None
        self.entry = None
        self.flags = None
        self.want = "none"
        self.effects = []
        self.exec_key = self.body_key = None

    def field(self, owner, index):
        matches = [k for k, i in self.layout[owner].items() if i == int(index)]
        require(len(matches) == 1, (owner, index))
        return matches[0]

    def read(self, raw):
        expr = re.sub(r"^(?:no_retag copy |copy |move |&mut |&|const )", "", raw)
        if expr in self.local:
            return self.local[expr]
        if expr in ("true", "false"):
            return expr
        deref = re.fullmatch(r"\(\*(_\d+)\)|\*(_\d+)", expr)
        if deref:
            return self.read(deref[1] or deref[2])
        m = re.fullmatch(r"\((.+)\.(\d+): (.+)\)", expr)
        require(m, expr)
        base, index, ty = m.groups()
        variant = re.fullmatch(r"\((.+) as (Some|Pending|Valid)\)", base)
        if variant:
            pointer = self.read(variant[1])
            tag = variant[2]
            if tag == "Some":
                require(pointer == "@lookup" and self.case != "None" and index == "0", expr)
                return "@execState"
            require(pointer == "@execState" and tag == self.case, expr)
            field = self.field("ExecState::" + tag, index)
            if (tag, field) == ("Pending", "req"):
                return "request"
            require((tag, field) == ("Valid", "admission"), expr)
            return "@admission"
        value = self.read(base)
        if value == "@core":
            field = self.field("Core", index)
            require(field in ("tip", "pending_apply", "blocks", "exec"), expr)
            return "@" + field
        if value == "qc":
            field = self.field("Qc", index)
            require(field in QC, expr)
            return "qc." + QC[field]
        if value in ("@tip", "s.tip"):
            field = self.field("Tip", index)
            require(field in TIP, expr)
            if value == "@tip" and self.tip is not None:
                return self.tip[field]
            return "s.tip." + TIP[field]
        # Factor the materialized (exec_ok, exec_req) pair out of the common continuation.
        require(isinstance(value, tuple) and len(value) == 2 and
                (index, ty) in (("0", "bool"), ("1", "std::option::Option<u64>")), expr)
        require(self.flags is None or self.flags == value, "multiple execution tuples")
        self.flags = value
        return "flags." + ("1" if index == "0" else "2")

    def assignment(self, lhs, expr):
        if not re.fullmatch(r"_\d+", lhs):
            place = re.fullmatch(r"\((.+)\.(\d+): .+\)", lhs)
            require(place and self.read(place[1]) == "@tip" and self.tip is not None, lhs)
            field = self.field("Tip", place[2])
            require(field in ("prev", "prev_qc") and self.effects == ["get", "signers", "replace"], lhs)
            self.tip[field] = self.read(expr)
            return
        require(lhs not in ("_1", "_2"), lhs)
        if m := re.fullmatch(r"discriminant\((.+)\)", expr):
            origin = self.read(m[1])
            require(origin in ("@lookup", "@execState"), expr)
            value = (int(self.case != "None") if origin == "@lookup" else self.tags[self.case])
        elif m := re.fullmatch(r"std::option::Option::<(.+)>::(None|Some\((.+)\))", expr):
            if m[2] == "None":
                value = "none"
            else:
                payload = self.read(m[3])
                if m[1] == "(Hash32, Hash32)":
                    require(isinstance(payload, tuple) and len(payload) == 2, expr)
                    payload = f"⟨{payload[0]}, {payload[1]}⟩"
                value = f"(some {payload})"
        elif m := re.fullmatch(r"(Tip|PendingApply) \{ (.+) \}", expr):
            record = {}
            for member in m[2].split(", "):
                name, operand = member.split(": ", 1)
                require(name not in record, member)
                record[name] = self.read(operand)
            require(record.keys() == self.layout[m[1]].keys(), expr)
            value = record
        elif m := re.fullmatch(r"\(((?:move|copy|const) _?\w+), ((?:move|copy|const) _?\w+)\)", expr):
            value = (self.read(m[1]), self.read(m[2]))
        else:
            value = self.read(expr)
        self.local[lhs] = value

    def call(self, name, args):
        def check(expected):
            require(args == expected, (name, args))

        if name == "BTreeMap::<Hash32, ExecState>::get::<Hash32>":
            require(len(args) == 2 and args[0] == "@exec", (name, args))
            self.effects.append("get")
            self.exec_key = args[1]
            return "@lookup"
        if name == "ExecutionAdmission::result":
            check(["@admission"])
            return "result"
        if name == "<Hash32 as PartialEq>::eq":
            require(len(args) == 2, args)
            return f"({args[0]} == {args[1]})"
        if name == "Core::signer_keys":
            check(["@core", "qc"])
            self.effects.append("signers")
            return "(signerKeys env qc)"
        if name == "<Qc as Clone>::clone":
            check(["qc"])
            return "qc"
        if name == "std::mem::replace::<Tip>":
            require(len(args) == 2 and args[0] == "@tip" and isinstance(args[1], dict)
                    and args[1].keys() == TIP.keys() and self.tip is None, name)
            self.effects.append("replace")
            self.tip = args[1].copy()
            return "s.tip"
        if name == "VecDeque::<PendingApply>::push_back":
            require(len(args) == 2 and args[0] == "@pending_apply" and isinstance(args[1], dict)
                    and args[1].keys() == {"height", "block_hash", "qc", "parent_hash", "parent_result"}, name)
            self.effects.append("push")
            self.entry = args[1]
        elif name == "BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>":
            require(len(args) == 2 and args[0] == "@blocks", name)
            self.effects.append("contains")
            self.body_key = args[1]
            return int(self.present)
        elif name == "machine::sync::<impl Core>::want":
            require(len(args) == 4 and args[0] == "@core", name)
            self.effects.append("want")
            self.want = f"some ⟨{args[1]}, {args[2]}, {args[3]}⟩"
        elif name == "round::<impl Core>::flush_pending_apply":
            check(["@core"])
            self.effects.append("flush")
        else:
            raise Unsupported(f"unexpected install call {name}")
        return "@unit"

    def walk(self, graph, visited):
        seen = set()
        block = "bb0"
        while block in graph and block not in seen:
            seen.add(block)
            for line in graph[block][:-1]:
                require(" = " in line, line)
                lhs, rhs = line.removesuffix(";").split(" = ", 1)
                self.assignment(lhs, rhs)
            end = graph[block][-1]
            if end == "return;":
                require(self.effects in (["get", "signers", "replace", "push", "contains", "flush"],
                                         ["get", "signers", "replace", "push", "contains", "want", "flush"]),
                        self.effects)
                require(self.flags is not None, "missing execution result")
                visited.update(seen)
                return
            if m := CALL.fullmatch(end):
                require(m[1] not in ("_1", "_2"), end)
                self.local[m[1]] = self.call(m[2], [self.read(arg) for arg in m[3].split(", ")])
                block = m[4]
            elif m := DROP.fullmatch(end):
                require(self.read(m[1]) in ("none", "s.tip.prevQC", "(signerKeys env qc)"), end)
                block = m[2]
            elif m := re.fullmatch(r"goto -> (bb\d+);", end):
                block = m[1]
            else:
                register, edges = switch(end)
                tag = self.read(register)
                if tag in ("true", "false"):
                    tag = int(tag == "true")
                require(type(tag) is int, end)
                block = edges.get(str(tag), edges["otherwise"])
        raise Unsupported(f"missing or cyclic install block {block}")


def render(graph, layout, tags):
    """Factor out the shared writes only after comparing every specialized path."""
    visited = set()
    paths = {}
    for case in CASES:
        for present in (False, True):
            path = Path(layout, tags, case, present)
            path.walk(graph, visited)
            paths[case, present] = path
    require(all(name in visited or lines == ["unreachable;"] for name, lines in graph.items()),
            "unaccounted normal blocks")
    common = paths["None", False]
    for (case, present), path in paths.items():
        require((path.tip, path.entry, path.exec_key, path.body_key) ==
                (common.tip, common.entry, common.exec_key, common.body_key),
                "path-dependent aggregate or lookup keys")
        require(path.flags == paths[case, False].flags and path.want == paths["None", present].want,
                "path-dependent execution or request values")
    tip, entry = common.tip, common.entry
    flags = "\n".join(f"  | {pattern} => ({ok}, {request})"
                      for case, pattern in CASES.items() for ok, request in [paths[case, False].flags])
    held = paths["None", True].want
    missing = paths["None", False].want
    return f"""-- Generated from the normal MIR of Core::install_commit.
import Sumeragi.CommitInstall

namespace Sumeragi.CompiledInstall
open CommitInstall
open VotePool (QC)

def execFlags (qc : QC) : Option Execution → Bool × Option UInt64
{flags}

def runWith (drain : Store → List Entry → Result) (env : Env) (s : State) (qc : QC) : Installed :=
  let flags := execFlags qc (env.exec {common.exec_key})
  let tip : Tip :=
    ⟨{tip['height']}, ⟨{tip['block_hash']}, {tip['result']}⟩,
      {tip['commit_qc']}, {tip['exec_ok']}, {tip['exec_req']},
      {tip['prev']}, {tip['prev_qc']}⟩
  let entry : Entry :=
    ⟨{entry['height']}, {entry['block_hash']}, {entry['qc']}, ⟨{entry['parent_hash']}, {entry['parent_result']}⟩⟩
  let want : Option Want :=
    if (s.blocks {common.body_key}).isSome then {held}
    else {missing}
  ⟨tip, want, drain s.blocks (s.pending ++ [entry])⟩

def run := runWith CommitInstall.flush

end Sumeragi.CompiledInstall
"""


def generate(mir: str) -> str:
    item = method(mir, ROUND, "install_commit", "(_1: &mut Core, _2: Qc) -> ()")
    tags = execution_tags(rust_item(MACHINE + "::enum ExecState")[2])
    layout = {t: fields(mir, t) for t in ("Qc", "Core", "Tip", "PendingApply", "ExecState::Pending",
                                           "ExecState::Valid")}
    return render(blocks(item), layout, tags)
