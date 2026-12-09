"""Translate normal returns and the one loop back-edge of Core::flush_pending_apply."""

from dataclasses import dataclass, field, replace
from pathlib import Path
import re

from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = Path(__file__).resolve().parents[2] / "formal/lean/Sumeragi/CompiledFlushProgram.lean"
ROUND = "crates/iroha_sumeragi/src/machine/round.rs"
CUSTODY = "crates/iroha_sumeragi/src/availability/artifact/custody.rs"
QUEUE = "std::collections::VecDeque<machine::PendingApply>"
BODY = "availability::artifact::custody::AvailableBody"
TABLE = f"std::collections::BTreeMap<types::Hash32, {BODY}>"
OUT = "std::vec::Vec<api::Action>"
CALL = re.compile(r"(_\d+) = (.+?)\((.*)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];")


def require(ok, detail):
    if not ok:
        raise Unsupported(f"flush_pending_apply: {detail}")


@dataclass
class State:
    # Names in the generated Lean code denote the typed values witnessed by
    # successful pattern matches. Their MIR origins are tracked independently.
    values: dict = field(default_factory=lambda: {"_1": "self"})
    pending: str = "entries"
    store: str = "store"
    stop: str = "drained"
    emitted: bool = False

    def fork(self):
        return replace(self, values=self.values.copy())

    def operand(self, text):
        op = re.fullmatch(r"(?:copy|move) (_\d+)", text)
        require(op and op[1] in self.values, text)
        return self.values[op[1]]


def translate(graph, layouts):
    """Symbolically follow every normal branch for one loop iteration."""
    seen = set()
    loop = None

    def field_name(typ, number):
        return next((k for k, i in layouts[typ].items() if i == int(number)), None)

    def assign(state, line):
        lhs, sep, rhs = line.removesuffix(";").partition(" = ")
        require(sep and re.fullmatch(r"_\d+", lhs), line)
        if rhs in ("const true", "const false"):
            value = "dropFlag"
        elif rhs == "HaltReason::SafetyRecordInconsistent":
            value = "inconsistentReason"
        elif m := re.fullmatch(r"discriminant\((_\d+)\)", rhs):
            value = ("tag", state.values.get(m[1]))
        elif m := re.fullmatch(r"(copy|move) \(\((_\d+) as Some\)\.0: (.+)\)", rhs):
            source = state.values.get(m[2])
            types = {"front": ("copy", "&machine::PendingApply"), "body": ("copy", "&" + BODY),
                     "entry": ("move", "machine::PendingApply"), "taken": ("move", BODY)}
            require(isinstance(source, tuple) and source[0] == "some" and
                    types[source[1]] == (m[1], m[3]), line)
            value = source[1]
        elif m := re.fullmatch(r"(&mut |&|copy |move )\(\(\*(_\d+)\)\.(\d+): (.+)\)", rhs):
            base = state.values.get(m[2])
            if base == "self":
                key = field_name("Core", m[3])
                allowed = {"pending_apply": (QUEUE, ["&", "&mut "]), "blocks": (TABLE, ["&", "&mut "]),
                           "out": (OUT, ["&mut "])}
                require(key in allowed and m[4] == allowed[key][0] and m[1] in allowed[key][1], line)
                value = (m[1], key)
            else:
                require(base in ("front", "header"), line)
                key = field_name("PendingApply" if base == "front" else "BlockHeader", m[3])
                projections = {"height": ("copy ", "u64", "height"), "parent_hash": ("&", "types::Hash32", "parent.blockHash"),
                               "parent_result": ("&", "types::Hash32", "parent.result"),
                               "block_hash": ("&", "types::Hash32", "blockHash")}
                require(key in projections and projections[key][:2] == (m[1], m[4]), line)
                obj = "front" if base == "front" else "body"
                value = ("field", f"{obj}.{projections[key][2]}", m[4])
        elif m := re.fullmatch(r"(&|move )\((_\d+)\.(\d+): (.+)\)", rhs):
            key = field_name("PendingApply", m[3])
            require(state.values.get(m[2]) == "entry", line)
            require((m[1], key, m[4]) in [("&", "block_hash", "types::Hash32"), ("move ", "qc", "message::Qc")], line)
            value = ("field", "entry.blockHash", "types::Hash32") if key == "block_hash" else "entry.qc"
        elif m := re.fullmatch(r"&(_\d+)", rhs):
            require(state.values.get(m[1]) == "header", line)
            value = "headerRef"
        elif m := re.fullmatch(r"no_retag copy \(\*(_\d+)\)", rhs):
            require(state.values.get(m[1]) == "headerRef", line)
            value = "header"
        elif m := re.fullmatch(r"(Ne|Eq)\((.+), (.+)\)", rhs):
            value = comparison(state, m[2], m[3], "u64", m[1] == "Ne")
        elif m := re.fullmatch(r"Action::CommitBlock \{ block: (move _\d+), commit_qc: (move _\d+) \}", rhs):
            require([state.operand(m[1]), state.operand(m[2])] == ["taken", "entry.qc"], line)
            value = "commitBlock"
        else:
            value = state.operand(rhs)
        state.values[lhs] = value

    def comparison(state, lhs, rhs, typ, unequal):
        left, right = state.operand(lhs), state.operand(rhs)
        require(all(isinstance(x, tuple) and x[0] == "field" and x[2] == typ for x in (left, right)),
                f"unbound {typ} comparison")
        return ("condition", f"{left[1]} {'!=' if unequal else '=='} {right[1]}")

    def call(state, match):
        dst, name, raw_args, target = match.groups()
        args = [state.operand(arg) for arg in raw_args.split(", ")]
        ops = {
            "VecDeque::<PendingApply>::front": ([("&", "pending_apply")], "front"),
            "BTreeMap::<Hash32, AvailableBody>::get::<Hash32>":
                ([("&", "blocks"), ("field", "front.blockHash", "types::Hash32")], "body"),
            "VecDeque::<PendingApply>::pop_front": ([("&mut ", "pending_apply")], "entry"),
            "BTreeMap::<Hash32, AvailableBody>::remove::<Hash32>":
                ([("&mut ", "blocks"), ("field", "entry.blockHash", "types::Hash32")], "taken"),
        }
        if name in ops:
            expected, binding = ops[name]
            require(args == expected and state.store == "store" and state.pending ==
                    ("tail" if binding == "taken" else "entries"), match[0])
            # Introduce collection updates at the immediate Option match.
            # A dropped/overwritten return value must never hide a mutation.
            successor = graph.get(target, [])
            require(len(successor) == 2 and re.fullmatch(
                rf"_\d+ = discriminant\({dst}\);", successor[0]), match[0])
            value = ("option", binding)
        elif name == "AvailableBody::header":
            require(args == ["body"], match[0])
            value = "header"
        elif name in ("<Hash32 as PartialEq>::ne", "<Hash32 as PartialEq>::eq"):
            value = comparison(state, *raw_args.split(", "), "types::Hash32", name.endswith("::ne"))
        elif name == "Core::halt":
            require(args == ["self", "inconsistentReason"] and state.stop != "inconsistent", match[0])
            require(graph.get(target) == ["return;"], "halt must return directly")
            state.stop = "inconsistent"
            value = "unit"
        elif name == "std::vec::Vec::<Action>::push":
            require(args == [("&mut ", "out"), "commitBlock"] and not state.emitted, match[0])
            state.emitted = True
            value = "unit"
        else:
            raise Unsupported(f"unsupported flush call {name}")
        state.values[dst] = value
        return target

    def walk(label, state, path):
        nonlocal loop
        if label in path:
            require(label == loop and state.emitted and state.stop != "inconsistent" and
                    state.pending == "tail" and state.store == "(erase store entry.blockHash)", "invalid back-edge")
            return f".emit ⟨taken,entry.qc⟩ {state.pending} {state.store}"
        require(label in graph, label)
        path = path | {label}
        seen.add(label)
        statements = graph[label]
        for line in statements[:-1]:
            assign(state, line)
        term = statements[-1]
        if m := CALL.fullmatch(term):
            if m[2] == "VecDeque::<PendingApply>::front":
                require(loop in (None, label) and not state.emitted, "unexpected second front")
                loop = label
            return walk(call(state, m), state, path)
        if m := re.fullmatch(r"goto -> (bb\d+);", term):
            return walk(m[1], state, path)
        if m := re.fullmatch(r"drop\((_\d+)\) -> \[return: (bb\d+), unwind continue\];", term):
            require(state.values.get(m[1]) == "entry" and state.pending == "tail" and not state.emitted, term)
            return walk(m[2], state, path)
        if term == "return;":
            require(not state.emitted, "a successful push must repeat the loop")
            return f".stop .{state.stop} {state.pending} {state.store}"
        branch = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[(.+)\];", term)
        require(branch, term)
        condition = state.values.get(branch[1])
        require(isinstance(condition, tuple), term)
        if condition[0] == "condition":
            edge = re.fullmatch(r"0: (bb\d+), otherwise: (bb\d+)", branch[2])
            require(edge, term)
            yes = walk(edge[2], state.fork(), path)
            no = walk(edge[1], state.fork(), path)
            return f"if {condition[1]} then\n{indent(yes)}\nelse\n{indent(no)}"
        require(condition[0] == "tag" and isinstance(condition[1], tuple) and condition[1][0] == "option", term)
        edge = re.fullmatch(r"1: (bb\d+), 0: (bb\d+), otherwise: (bb\d+)", branch[2])
        require(edge and graph.get(edge[3]) == ["unreachable;"], term)
        seen.add(edge[3])
        name = condition[1][1]
        some_state, none_state = state.fork(), state.fork()
        # Bind only the discriminated Option register, not any other value
        # with a similar origin. The tag was assigned from this exact place.
        tag = re.fullmatch(rf"{branch[1]} = discriminant\((_\d+)\);", statements[-2])
        require(tag, "tag must be read directly from the switched option")
        some_state.values[tag[1]] = ("some", name)
        none_state.values[tag[1]] = ("none", name)
        if name == "front":
            subject, absent, present = "entries", "[]", "front :: _"
            some_state.stop = "missing"
        elif name == "body":
            subject, absent, present = "store front.blockHash", "none", "some body"
        elif name == "entry":
            subject, absent, present = "entries", "[]", "entry :: tail"
            some_state.pending = "tail"
        else:
            subject, absent, present = "store entry.blockHash", "none", "some taken"
            some_state.store = "(erase store entry.blockHash)"
        no = walk(edge[2], none_state, path)
        yes = walk(edge[1], some_state, path)
        return f"match {subject} with\n| {absent} =>\n{indent(no)}\n| {present} =>\n{indent(yes)}"

    code = walk("bb0", State(), set())
    require(seen == set(graph) and loop is not None, "untranslated normal block or missing loop")
    return code


def indent(text):
    return "\n".join("  " + line for line in text.splitlines())


def generate(mir):
    layouts = {name: fields(mir, name) for name in ["Core", "PendingApply", "BlockHeader"]}
    body = fields(mir, "AvailableBody::<Source>")
    accessor = method(mir, CUSTODY, "header", "(_1: &AvailableBody<Source>) -> &BlockHeader")
    require(blocks(accessor) == {"bb0": [f"_0 = &((*_1).{body['header']}: message::BlockHeader);", "return;"]},
            "unrecognized AvailableBody::header")
    graph = blocks(method(mir, ROUND, "flush_pending_apply", "(_1: &mut Core) -> ()"))
    code = translate(graph, layouts)
    return """import Sumeragi.CommitInstall

/-! Generated from the production rustc MIR by sumeragi_flush_mir.py. -/
namespace Sumeragi.CompiledFlush
open CommitInstall

inductive Head where
  | stop (reason : Stop) (pending : List Entry) (blocks : Store)
  | emit (action : Applied) (pending : List Entry) (blocks : Store)

/-- One normal iteration up to return or its loop back-edge. -/
def head (store : Store) (entries : List Entry) : Head :=
""" + indent(code) + "\n\nend Sumeragi.CompiledFlush\n"
