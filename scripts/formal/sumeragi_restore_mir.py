"""Lower the production reducer's startup restore path from its dev-profile MIR.

`Core::restore` reads one durable record per local key, may run the R5 restart
recommit, classifies every record against the tip it ends with and enters the
next height. The pure helpers (`read_record`, `RestartPlan::classify` and its
accessors, `recommit_candidate`, `record_has_round_certificates`,
`record_round_certificates_verify`, `record_matches_tip`) are lowered by a
symbolic tree walk: a discriminant switch becomes a Lean `match`, a Boolean
switch an `if`, and every call must be in the interpreted table below. The three
iterator loops of `restore` are lowered at their `Iterator::next` headers into
structurally recursive definitions whose bodies come from the same walk. Any
other statement, terminator or call raises `Unsupported`. Cleanup blocks are
checked for ownership glue only (`sumeragi_enter_mir.checked_graph`).

`check_recommit` (package `intake`), `install_commit`, `SafetyRecord::decode`,
the two record signature checks, `EpochConfig::contains`, `Core::config` and
the certificate verifier stay observations; `Core::halt` and
`Core::local_fault` are checked to write only `halted` and the action queue.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

from isi_catalog import ROOT
import sumeragi_reducer_mir as reducer
from sumeragi_reducer_mir import Unsupported, fields
from sumeragi_enter_mir import checked_graph, part, source_fields

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledRestoreProgram.lean"
RESTART = "crates/iroha_sumeragi/src/machine/restart.rs"
SAFETY = "crates/iroha_sumeragi/src/safety.rs"
MESSAGE = "crates/iroha_sumeragi/src/message.rs"
TYPES = "crates/iroha_sumeragi/src/types.rs"
MACHINE = "crates/iroha_sumeragi/src/machine/mod.rs"


def require(test, detail):
    if not test:
        raise Unsupported(f"unsupported restore MIR: {detail}")


# ---------------------------------------------------------------------------
# MIR items

def item(mir, header):
    """Exactly one item whose header matches; returns its text through the closing brace."""
    hits = list(re.finditer(r"^" + header + r" \{$", mir, re.M))
    require(len(hits) == 1, f"expected one item for {header}: {len(hits)}")
    end = mir.find("\n}", hits[0].end())
    require(end > 0, header)
    return mir[hits[0].start():end + 2]


def impl_header(path, name, signature):
    return (r"fn [\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::"
            + re.escape(name) + re.escape(signature))


ROOTS = {
    "classify": (SAFETY, "(_1: std::option::Option<SafetyRecord>, _2: u64) -> RestartPlan"),
    "abstain_below": (SAFETY, "(_1: &RestartPlan) -> u64"),
    "unanchored": (SAFETY, "(_1: &RestartPlan) -> bool"),
    "record": (SAFETY, "(_1: &RestartPlan) -> std::option::Option<&SafetyRecord>"),
    "local_fault": (SAFETY, "(_1: &RestartPlan) -> std::option::Option<LocalFault>"),
    "record_has_round_certificates": (RESTART, "(_1: &SafetyRecord) -> bool"),
    "record_round_certificates_verify": (RESTART, "(_1: &Core, _2: &SafetyRecord) -> bool"),
    "record_matches_tip": (RESTART, "(_1: &Core, _2: &SafetyRecord) -> bool"),
    "restore": (RESTART, "(_1: &mut Core, _2: &[RecordState]) -> ()"),
}
FREE = {
    "read_record": "fn read_record(_1: &dyn crypto::Crypto, _2: &Hash32, _3: &types::PublicKey, _4: &RecordState) -> std::result::Result<std::option::Option<SafetyRecord>, safety::RecordError>",
    "recommit_candidate": "fn recommit_candidate(_1: &[std::option::Option<SafetyRecord>], _2: u64) -> std::option::Option<&SafetyRecord>",
}


class Library:
    def __init__(self, mir):
        self.mir = mir
        self.graphs, self.closures, self.visited = {}, {}, {}
        for name, (path, sig) in ROOTS.items():
            self.add(name, item(mir, impl_header(path, name, sig)))
        for name, header in FREE.items():
            self.add(name, item(mir, re.escape(header)))
        # Closures of the lowered roots, keyed by the closure token in their environment type.
        pattern = (r"^fn (?:[\w:]*<impl at [^>]+>::)?((?:record_matches_tip|record_round_certificates_verify|"
                   r"record_has_round_certificates|recommit_candidate)(?:::\{closure#\d+\})+)\(_1: (?:&mut )?(\{closure@[^}]+\})")
        for m in re.finditer(pattern, mir, re.M):
            require(m[2] not in self.closures, m[2])
            self.closures[m[2]] = m[1]
            end = mir.find("\n}", m.end())
            self.add(m[1], mir[m.start():end + 2], header_done=True)
        require(len(self.closures) == 13, f"closure set changed: {sorted(self.closures.values())}")
        promoted = item(mir, impl_header(RESTART, "record_matches_tip::{closure#0}::promoted[0]", "")
                        .replace("fn ", "const ", 1) + r": &VoteKind =")
        require(re.sub(r"\s+", " ", promoted).endswith("bb0: { _1 = VoteKind::Commit; _0 = &_1; return; } }"), promoted)
        self.layout = {
            "Core": fields(mir, "Core"),
            "SafetyRecord": source_fields("SafetyRecord", SAFETY),
            "RecordedTimeout": source_fields("RecordedTimeout", SAFETY),
            "RecordedProposal": source_fields("RecordedProposal", SAFETY),
            "Qc": source_fields("Qc", MESSAGE),
            "TimeoutCert": source_fields("TimeoutCert", MESSAGE),
            "EpochConfig": source_fields("EpochConfig", TYPES),
            "HeightConfig": source_fields("HeightConfig", TYPES),
            "LocalKey": source_fields("LocalKey", MACHINE),
            "Tip": source_fields("Tip", MACHINE),
        }
        self.leaf_writes = {n: core_leaf(mir, n) for n in ("halt", "local_fault")}

    def add(self, name, text, header_done=False):
        require(name not in self.graphs, name)
        self.graphs[name] = checked_graph(text)
        self.visited[name] = set()

    def closure(self, token):
        require(token in self.closures, token)
        return self.closures[token]

    def audit(self):
        for name, graph in self.graphs.items():
            for pc in set(graph) - self.visited[name]:
                require(graph[pc] == ["unreachable;"], f"uninterpreted block {name} {pc}: {graph[pc]}")


def core_leaf(mir, name):
    """`Core::halt` and `Core::local_fault` write only these Core fields."""
    sig = {"halt": "(_1: &mut Core, _2: HaltReason) -> ()", "local_fault": "(_1: &mut Core, _2: LocalFault) -> ()"}[name]
    body = item(mir, impl_header(MACHINE, name, sig))
    graph = checked_graph(body)
    written = sorted(set(int(x) for x in re.findall(r"\(\(\*_1\)\.(\d+): [^)]*\)(?: = |\b)", "\n".join(
        l for code in graph.values() for l in code if re.match(r"(?:_\d+ = &mut )?\(\(\*_1\)\.\d+", l)))))
    reads = set(int(x) for code in graph.values() for l in code for x in re.findall(r"\(\*_1\)\.(\d+)", l))
    calls = sorted(set(re.findall(r"= ([\w:<>]+)\(", "\n".join(l for c in graph.values() for l in c if " -> [" in l))))
    allowed = {"halt": ({11, 13}, ["std::option::Option::<HaltReason>::is_none", "std::vec::Vec::<Action>::push"]),
               "local_fault": ({13}, ["std::vec::Vec::<Action>::push"])}[name]
    require(reads == allowed[0] and calls == allowed[1], (name, reads, calls))
    return sorted(reads), written


# ---------------------------------------------------------------------------
# Symbolic values: a Lean term and a type tag.

class V:
    __slots__ = ("e", "t")

    def __init__(self, e, t):
        self.e, self.t = e, t

    def __repr__(self):
        return f"V({self.e!r}, {self.t!r})"

    def __eq__(self, other):
        return isinstance(other, V) and (self.e, self.t) == (other.e, other.t)


def wrap(s):
    return s if re.fullmatch(r"[\w.₀-₉']+|\(.*\)|\[.*\]", s) and balanced(s) else f"({s})"


def balanced(s):
    depth = 0
    for i, ch in enumerate(s):
        depth += ch in "(["
        depth -= ch in ")]"
        if depth == 0 and i < len(s) - 1 and s[0] in "([":
            return False
    return depth == 0


OPTION = ("Option", [("None", "none", None), ("Some", "some", "x")])
ENUMS = {
    "Option": OPTION,
    "Plan": ("RestartPlan", [("Unanchored", ".unanchored", None), ("Past", ".past", None),
                             ("Resume", ".resume", "r"), ("Ahead", ".ahead", "r")]),
    "RecordState": ("RecordState", [("Present", ".present", "bytes"), ("Absent", ".absent", None)]),
    "TryResult": ("Except", [("Continue", ".ok", "v"), ("Break", ".error", "e")]),
    "TryOption": ("Option", [("Continue", "some", "v"), ("Break", "none", None)]),
    "Result": ("Except", [("Ok", ".ok", "v"), ("Err", ".error", "e")]),
    "ResultQc": ("Except", [("Ok", ".ok", "qc"), ("Err", ".error", "reason")]),
}
LEAN_FIELD = {
    "SafetyRecord": {"instance": ("instanceId", "Nat"), "epoch": ("epoch", "Nat"), "key": ("key", "Nat"),
                     "height": ("height", "u64"), "parent_commit_qc": ("parentCommitQc", "Opt:Qc"),
                     "proposal": ("proposal", "Opt:RecordedProposal"), "timeout": ("timeout", "Opt:RecordedTimeout"),
                     "lock": ("lock", "Opt:Qc"), "high_tc": ("highTc", "Opt:TimeoutCert"),
                     "alternate_tc": ("alternateTc", "Opt:TimeoutCert")},
    "Qc": {"kind": ("kind", "VoteKind"), "height": ("height", "u64"), "view": ("view", "u64"),
           "block_hash": ("blockHash", "Nat"), "result": ("result", "Nat")},
    "TimeoutCert": {"height": ("height", "u64"), "view": ("view", "u64")},
    "RecordedTimeout": {"view": ("view", "u64"), "high_pqc": ("highPqc", "Opt:Qc")},
    "RecordedProposal": {"view": ("view", "u64"), "justify": ("justify", "Opt:TimeoutCert"),
                         "exclusion": ("exclusion", "Opt:TimeoutCert")},
}
TYPE_OF_RUST = {"safety::SafetyRecord": "SafetyRecord", "SafetyRecord": "SafetyRecord", "message::Qc": "Qc",
                "Qc": "Qc", "message::TimeoutCert": "TimeoutCert", "TimeoutCert": "TimeoutCert",
                "safety::RecordedTimeout": "RecordedTimeout", "RecordedTimeout": "RecordedTimeout",
                "safety::RecordedProposal": "RecordedProposal", "RecordedProposal": "RecordedProposal",
                "types::EpochConfig": "EpochConfig", "EpochConfig": "EpochConfig"}


class Leaf:
    """A path end inside a loop body or function."""

    def __init__(self, kind, env, effects):
        self.kind, self.env, self.effects = kind, env, effects


class Walk:
    """Lower one MIR function to a Lean term by walking its normal control flow as a tree."""

    def __init__(self, lib, name, args, ctx=None):
        self.lib, self.name, self.ctx = lib, name, ctx
        self.graph = lib.graphs[name]
        self.args = args
        self.counter = ctx.counter if ctx else [0]

    def fresh(self, base):
        self.counter[0] += 1
        return f"{base}{self.counter[0]}"

    def lower(self):
        env = {f"_{i}": a for i, a in enumerate(self.args, 1)}
        return self.block("bb0", env, [], frozenset())

    # -- operands ----------------------------------------------------------
    def read(self, s, env):
        s = s.strip()
        s = re.sub(r"^(?:no_retag copy |copy |move |&mut |&)", "", s)
        if re.fullmatch(r"_\d+", s):
            require(s in env, f"{self.name}: unassigned {s}")
            return env[s]
        if m := re.fullmatch(r"\(\*(_\d+|.+)\)", s):
            return self.deref(self.read(m[1], env))
        if m := re.fullmatch(r"const (\d+)_(?:u64|usize)", s):
            return V(m[1], "lit")
        if s in ("const true", "const false"):
            return V(s[6:], "boolLit")
        if m := re.fullmatch(r"const ZeroSized: (\{closure@[^}]+\})", s):
            return V(("closure", self.lib.closure(m[1]), ()), "closure")
        if m := re.fullmatch(r"const <([\w:]+) as std::mem::SizedTypeProperties>::(ALIGN|SIZE)", s):
            return V((m[2], m[1]), "layoutConst")
        if s == "const machine::restart::<impl machine::Core>::record_matches_tip::{closure#0}::promoted[0]":
            return V(".commit", "VoteKind")
        if s == "const std::option::Option::<Infallible>::None":
            return V("none", "residualNone")
        if (m := re.fullmatch(r"\(\((.+) as (\w+)\)\.(\d+): (.+)\)", s)) and paren_balanced(m[1]):
            return self.variant(self.read(m[1], env), m[2], int(m[3]), env)
        if (m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", s)) and paren_balanced(m[1]):
            return self.field(self.read(m[1], env), int(m[2]), m[3])
        raise Unsupported(f"{self.name}: unknown operand {s}")

    def deref(self, v):
        # References are transparent; only a raw pointer from `BoxDerefTransmute` is dereferenced.
        if v.t.startswith("Ptr:"):
            return V(v.e, v.t[4:])
        return v

    def variant(self, v, tag, index, env):
        key = ("bind", v.e if isinstance(v.e, str) else repr(v.e), tag, index)
        require(key in env, f"{self.name}: variant {tag} of {v} read outside its arm")
        return env[key]

    def field(self, v, n, typ):
        t = v.t
        if t == "Core":
            name = self.layout_name("Core", n)
            if name == "tip":
                return V(v.e, "Tip")
            if name == "cfg":
                return V(f"{v.e}.cfg", "HeightConfig")
            if name == "crypto":
                return V(f"{v.e}.crypto", "Box:Crypto")
            if name == "instance":
                return V(f"{v.e}.instanceId", "Nat")
            if name == "height":
                return V(f"{v.e}.height", "u64")
            if name == "genesis":
                return V(f"{v.e}.genesis", "u64")
            if name == "keys":
                return V("keys", "Keys")
            if name == "halted":
                return V(self.post("halted"), "OptHalt")
            raise Unsupported(f"{self.name}: Core field {name}")
        if t == "Tip":
            name = self.layout_name("Tip", n)
            require(name in ("height", "block_hash", "result"), name)
            if name == "height":
                return V(self.post("tip") if self.post_install() else f"{v.e}.tipHeight", "u64")
            require(not self.post_install(), "tip hash read after install")
            return V(f"{v.e}." + {"block_hash": "tipHash", "result": "tipResult"}[name], "Nat")
        if t == "HeightConfig":
            name = self.layout_name("HeightConfig", n)
            if name == "epoch":
                return V(v.e, "Box:EpochConfig")
            if name == "committee":
                return V(v.e, "Committee")
            raise Unsupported(f"{self.name}: HeightConfig field {name}")
        if t == "EpochConfig":
            name = self.layout_name("EpochConfig", n)
            require(name == "id", name)
            return V(f"{v.e}.epochId", "Nat")
        if t == "LocalKey":
            require(self.layout_name("LocalKey", n) == "pk", n)
            return v_pk(v)
        if t in LEAN_FIELD:
            name = self.layout_name(t, n)
            require(name in LEAN_FIELD[t], f"{self.name}: {t}.{name} is not read by this fragment")
            lean, ty = LEAN_FIELD[t][name]
            return V(f"{wrap(v.e)}.{lean}", ty)
        if t.startswith("Box:") and n == 0:
            return V(v.e, "Unique:" + t[4:])
        if t == "closureEnv":
            caps = v.e
            require(n < len(caps), (v, n))
            return caps[n]
        raise Unsupported(f"{self.name}: field {n} of {v}")

    def layout_name(self, owner, n):
        layout = self.lib.layout[owner]
        name = next((k for k, i in layout.items() if i == n), None)
        require(name is not None, (owner, n))
        return name

    def post_install(self):
        return bool(self.ctx and self.ctx.installed)

    def post(self, what):
        require(self.ctx and self.ctx.installed, f"{what} read outside the R5 continuation")
        return {"halted": f"(install {self.ctx.installed}).2", "tip": f"(install {self.ctx.installed}).1"}[what]

    # -- right-hand sides --------------------------------------------------
    def rhs(self, s, env):
        if m := re.fullmatch(r"(Le|Lt|Ge|Gt|Eq|Ne|Sub|BitAnd|Not)\((.*)\)", s):
            ops = [self.read(x, env) for x in part(m[2])]
            return self.prim(m[1], ops)
        if m := re.fullmatch(r"discriminant\((.+)\)", s):
            return V(("disc", self.read(m[1], env)), "disc")
        if m := re.fullmatch(r"(?:copy|move) (.+) as \*const ((?:dyn )?[\w:]+) \(BoxDerefTransmute\)", s):
            v = self.read(m[1], env)
            require(v.t.startswith("Unique:"), s)
            return V(v.e, "Ptr:" + v.t[7:])
        if m := re.fullmatch(r"copy (_\d+) as \*const \(\) \(PtrToPtr\)", s):
            v = self.read(m[1], env)
            require(v.t.startswith("Ptr:"), s)
            return V(("erased", v.e), "erased")
        if m := re.fullmatch(r"copy (_\d+) as usize \(Transmute\)", s):
            v = self.read(m[1], env)
            require(v.t == "erased", s)
            return V(("addr", v.e[1]), "addr")
        if m := re.fullmatch(r"\{closure@[^}]+\} \{ (.+) \}", s):
            token = s[:s.index("} {") + 1]
            caps = []
            for cap in part(m[1]):
                cname, _, val = cap.partition(": ")
                caps.append(self.read(val, env))
            return V(("closure", self.lib.closure(token), tuple(caps)), "closure")
        if m := re.fullmatch(r"\((?:move|copy) (_\d+), (?:move|copy) (_\d+)\)", s):
            a, b = self.read(m[1], env), self.read(m[2], env)
            return V(f"({a.e}, {b.e})", "pair")
        if m := re.fullmatch(r"std::option::Option::<[^;]+>::None", s):
            return V("none", "Opt:?")
        if m := re.fullmatch(r"std::option::Option::<[^;]+>::Some\((.+)\)", s):
            v = self.read(m[1], env)
            return V(f"some {wrap(v.e)}", "Opt:" + v.t)
        if m := re.fullmatch(r"std::result::Result::<[^;]+>::(Ok|Err)\((.+)\)", s):
            v = self.read(m[2], env)
            return V(f".{'ok' if m[1] == 'Ok' else 'error'} {wrap(v.e)}", "ResultVal")
        if m := re.fullmatch(r"RestartPlan::(Unanchored|Past)", s):
            return V("." + m[1].lower(), "Plan")
        if m := re.fullmatch(r"RestartPlan::(Resume|Ahead)\(move (_\d+)\)", s):
            v = self.read(m[2], env)
            require(v.t == "SafetyRecord", v)
            return V(f".{m[1].lower()} {wrap(v.e)}", "Plan")
        if m := re.fullmatch(r"safety::RecordError::(WrongInstance|WrongKey)", s):
            return V("." + m[1][0].lower() + m[1][1:], "RecordError")
        if m := re.fullmatch(r"HaltReason::(SafetyRecordCorrupt|SafetyRecordInconsistent)", s):
            return V("." + m[1][0].lower() + m[1][1:], "HaltReason")
        if s == "LocalFault::RecordMissing":
            return V(".recordMissing", "LocalFault")
        if m := re.fullmatch(r"LocalFault::StoreBehindRecord \{ record_height: move (_\d+) \}", s):
            v = self.read(m[1], env)
            require(v.t == "u64", v)
            return V(f".storeBehindRecord {wrap(v.e)}", "LocalFault")
        require(not re.search(r" as \*const | as \*mut | as usize |PtrMetadata\(", s), f"{self.name}: cast {s}")
        return self.read(s, env)

    def prim(self, op, ops):
        kinds = [o.t for o in ops]
        if op in ("Le", "Lt", "Ge", "Gt", "Eq", "Ne") and all(k in ("u64", "lit") for k in kinds):
            a, b = (wrap(o.e) for o in ops)
            sym = {"Le": "≤", "Lt": "<", "Ge": "≥", "Gt": ">", "Eq": "==", "Ne": "!="}[op]
            if op in ("Eq", "Ne"):
                return V(f"{a} {sym} {b}", "bool")
            return V(f"decide ({a} {sym} {b})", "bool")
        if op == "Not" and kinds == ["bool"]:
            return V(f"!{wrap(ops[0].e)}", "bool")
        # Pointer validity checks emitted by debug assertions.
        if op == "Sub" and kinds == ["layoutConst", "lit"] and ops[0].e[0] == "ALIGN" and ops[1].e == "1":
            return V(("mask", ops[0].e[1]), "ptrcheck")
        if op == "BitAnd" and kinds == ["addr", "ptrcheck"] and ops[1].e[0] == "mask":
            return V(("and", ops[0].e, ops[1].e), "ptrcheck")
        if op == "Eq" and kinds == ["ptrcheck", "lit"] and ops[0].e[0] == "and" and ops[1].e == "0":
            return V(("aligned", ops[0].e), "ptrcheck")
        if op == "Eq" and kinds == ["addr", "lit"] and ops[1].e == "0":
            return V(("isNull", ops[0].e), "ptrcheck")
        if op == "Ne" and kinds == ["layoutConst", "lit"] and ops[0].e[0] == "SIZE" and ops[1].e == "0":
            return V(("sized", ops[0].e[1]), "ptrcheck")
        if op == "BitAnd" and kinds[0] == "ptrcheck" and ops[0].e[0] == "isNull" and (
                (kinds[1] == "boolLit" and ops[1].e == "true") or (kinds[1] == "ptrcheck" and ops[1].e[0] == "sized")):
            return V(("nullAnd", ops[0].e, ops[1].e), "ptrcheck")
        if op == "Not" and kinds == ["ptrcheck"] and ops[0].e[0] == "nullAnd":
            return V(("notNull", ops[0].e), "ptrcheck")
        raise Unsupported(f"{self.name}: primitive {op}{ops}")

    # -- control flow ------------------------------------------------------
    def block(self, pc, env, effects, path):
        require(pc in self.graph, f"{self.name}: missing {pc}")
        if self.ctx and pc in self.ctx.headers and self.ctx.headers[pc] is not None:
            return self.ctx.at_header(self, pc, env, effects)
        require(pc not in path, f"{self.name}: unexpected backedge to {pc}")
        path = path | {pc}
        self.lib.visited[self.name].add(pc)
        env = dict(env)
        code = self.graph[pc]
        for row in code[:-1]:
            m = re.fullmatch(r"(.+?) = (.+);", row)
            require(m, f"{self.name} {pc}: {row}")
            lhs, value = m[1], self.rhs(m[2], env)
            if re.fullmatch(r"_\d+", lhs):
                env[lhs] = value
            else:
                effects = effects + [self.store(lhs, value, env)]
        return self.term(pc, code[-1], env, effects, path)

    def store(self, lhs, value, env):
        m = re.fullmatch(r"\(\(\*(_\d+)\)\.(\d+): .+\)", lhs)
        require(m and self.ctx is not None, f"{self.name}: store to {lhs}")
        target = env[m[1]]
        require(target.t == "KeyRef", f"{self.name}: store through {target}")
        name = self.layout_name("LocalKey", int(m[2]))
        op = {"abstain_below": ".setAbstain", "unanchored": ".setUnanchored", "restore": ".setRestore"}.get(name)
        require(op, f"{self.name}: LocalKey.{name} written")
        return f"{op} {target.e} {wrap(value.e)}"

    def term(self, pc, op, env, effects, path):
        if op == "return;":
            return self.ret(env, effects)
        if m := re.fullmatch(r"goto -> (bb\d+);", op):
            return self.block(m[1], env, effects, path)
        if op == "unreachable;":
            raise Unsupported(f"{self.name}: reached unreachable {pc}")
        if m := re.fullmatch(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
            place = re.fullmatch(r"\(\(\*(_\d+)\)\.(\d+): .+\)", m[1])
            if place and env.get(place[1], V(None, None)).t == "KeyRef":
                # Dropping the old `LocalKey.restore` immediately before it is overwritten.
                require(self.layout_name("LocalKey", int(place[2])) == "restore", op)
            else:
                self.read(m[1], env)
            return self.block(m[2], env, effects, path)
        if m := re.fullmatch(r"switchInt\((?:move |copy )?(_\d+)\) -> \[(.+)\];", op):
            return self.switch(env[m[1]], m[2], env, effects, path)
        if m := re.fullmatch(r'assert\((?:copy|move) (_\d+), "([^"]+)"(.*?)\) -> \[success: (bb\d+), unwind unreachable\];', op):
            self.check_assert(env[m[1]], m[2], [self.read(x, env) for x in part(m[3].removeprefix(", "))], op)
            return self.block(m[4], env, effects, path)
        if m := re.fullmatch(r"(_\d+) = (.+) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
            call = m[2]
            split = re.search(r"\((?=(?:move |copy |const |\)$))", call)
            require(split and call.endswith(")"), op)
            name, args = call[:split.start()], [self.read(x, env) for x in part(call[split.end():-1])]
            saved = self.ctx.installed if self.ctx else None
            result, effects = self.call(name, args, env, effects)
            env = dict(env)
            env[m[1]] = result
            try:
                return self.block(m[3], env, effects, path)
            finally:
                # The post-install view belongs to this subtree only.
                if self.ctx:
                    self.ctx.installed = saved
        raise Unsupported(f"{self.name} {pc}: {op}")

    def check_assert(self, v, message, extra, op):
        if message.startswith("misaligned pointer dereference"):
            require(v.t == "ptrcheck" and v.e[0] == "aligned" and len(extra) == 2
                    and extra[0].t == "layoutConst" and extra[0].e[0] == "ALIGN"
                    and extra[1].t == "addr" and v.e[1][1] == extra[1].e and v.e[1][2] == ("mask", extra[0].e[1]), op)
        elif message in ("null reference produced", "null pointer dereference occurred"):
            require(v.t == "ptrcheck" and v.e[0] == "notNull" and not extra, op)
        else:
            raise Unsupported(f"{self.name}: assert {message}")

    def ret(self, env, effects):
        if self.ctx:
            return self.ctx.leaf(self, "return", env, effects)
        require(not effects, f"{self.name}: pure function with effects {effects}")
        require("_0" in env, f"{self.name}: no result")
        return env["_0"].e

    def switch(self, v, arms_text, env, effects, path):
        arms = {}
        for arm in arms_text.split(", "):
            k, _, target = arm.partition(": ")
            require(k not in arms, arms_text)
            arms[k] = target
        require("otherwise" in arms, arms_text)
        if v.t == "boolLit":
            return self.block(arms.get("1" if v.e == "true" else "0", arms["otherwise"]), env, effects, path)
        if v.t == "bool":
            require(set(arms) == {"0", "otherwise"}, arms_text)
            yes = self.block(arms["otherwise"], env, effects, path)
            no = self.block(arms["0"], env, effects, path)
            cond = f"({v.e} : Bool)" if v.e.startswith("(match") else v.e
            return f"(if {cond} then {yes} else {no})"
        require(v.t == "disc", f"{self.name}: switch on {v}")
        scrut = v.e[1]
        if self.ctx and scrut.t.startswith("loopItem:"):
            return self.ctx.at_item(self, scrut, arms, env, effects, path)
        family = self.family(scrut.t)
        lean_name, variants = ENUMS[family]
        out, covered = [], set()
        for idx, (rust, ctor, var) in enumerate(variants):
            target = arms.get(str(idx))
            if target is None:
                continue
            covered.add(idx)
            out.append(self.arm(scrut, rust, ctor, var, target, env, effects, path))
        rest = [i for i in range(len(variants)) if i not in covered]
        other = arms["otherwise"]
        if rest:
            require(self.graph[other] != ["unreachable;"], f"{self.name}: uncovered variants go to unreachable")
            # Same continuation for every remaining variant: render a wildcard.
            body = self.block(other, env, effects, path)
            out.append(f"| _ => {body}")
        else:
            require(self.graph[other] == ["unreachable;"], f"{self.name}: otherwise arm reachable")
            self.lib.visited[self.name].add(other)
        return f"(match {scrut.e} with " + " ".join(out) + ")"

    def family(self, t):
        if t.startswith("Opt:"):
            return "Option"
        if t in ENUMS:
            return t
        raise Unsupported(f"{self.name}: no enum family for {t}")

    def arm(self, scrut, rust, ctor, var, target, env, effects, path):
        env = dict(env)
        if var is None:
            pattern = ctor
        else:
            name = self.fresh(var)
            pattern = f"{ctor} {name}"
            env[("bind", scrut.e if isinstance(scrut.e, str) else repr(scrut.e), rust, 0)] = V(name, payload(scrut.t, rust))
        body = self.block(target, env, effects, path)
        if var is not None and "\x00" not in body and not re.search(r"\b" + re.escape(pattern.split()[-1]) + r"\b", body):
            pattern = f"{ctor} _"
        return f"| {pattern} => {body}"

    # -- calls -------------------------------------------------------------
    def call(self, name, a, env, effects):
        n = re.sub(r"\{closure@[^}]+\}", "{closure}", name)
        if n == "core::num::<impl u64>::saturating_add":
            require(a[0].t == "u64" and a[1].t == "lit", a)
            return V(f"sat {wrap(a[0].e)} {a[1].e}", "u64"), effects
        if n == "core::num::<impl u64>::checked_add":
            require(a[0].t == "u64" and a[1].t == "lit", a)
            return V(f"checkedAdd {wrap(a[0].e)} {a[1].e}", "Opt:u64"), effects
        if n == "<std::option::Option<u64> as Try>::branch":
            return V(a[0].e, "TryOption"), effects
        if n == "<std::result::Result<SafetyRecord, safety::RecordError> as Try>::branch":
            require(a[0].t == "Decoded", a)
            return V(a[0].e, "TryResult"), effects
        if n == "<std::option::Option<&SafetyRecord> as FromResidual<std::option::Option<Infallible>>>::from_residual":
            require(a[0].t == "residualNone", a)
            return V("none", "Opt:SafetyRecord"), effects
        if n == "<std::result::Result<std::option::Option<SafetyRecord>, safety::RecordError> as FromResidual<std::result::Result<Infallible, safety::RecordError>>>::from_residual":
            require(a[0].t == "residual", a)
            return V(f".error {wrap(a[0].e)}", "ResultVal"), effects
        if n in ("Box::<SafetyRecord>::new", "std::option::Option::<&SafetyRecord>::cloned",
                 "<Qc as Clone>::clone"):
            return a[0], effects
        if n in ("<std::vec::Vec<u8> as Deref>::deref", "<std::vec::Vec<std::option::Option<SafetyRecord>> as Deref>::deref",
                 "<std::vec::Vec<machine::LocalKey> as Deref>::deref", "<std::vec::Vec<machine::LocalKey> as DerefMut>::deref_mut"):
            return a[0], effects
        if n == "SafetyRecord::check_consistency":
            require(self.name == "record_round_certificates_verify" and a[0].t == "SafetyRecord", a)
            return V(f"core.consistent {wrap(a[0].e)}", "Consistency"), effects
        if n == "std::result::Result::<(), safety::RecordError>::is_err":
            require(a[0].t == "Consistency", a)
            return V(f"!{wrap(a[0].e)}", "bool"), effects
        if n == "std::option::Option::<Box<TimeoutCert>>::as_deref":
            require(a[0].t == "Opt:TimeoutCert", a)
            return a[0], effects
        if n == "SafetyRecord::decode":
            require(a[0].t == "Crypto", a)
            return V(f"decode {wrap(a[1].e)}", "Decoded"), effects
        if n in ("<&Hash32 as PartialEq>::ne", "<&types::PublicKey as PartialEq>::ne", "<EpochId as PartialEq>::ne"):
            return V(f"{wrap(a[0].e)} != {wrap(a[1].e)}", "bool"), effects
        if n in ("<EpochId as PartialEq>::eq", "<(Hash32, Hash32) as PartialEq>::eq", "<VoteKind as PartialEq>::eq"):
            return V(f"{wrap(a[0].e)} == {wrap(a[1].e)}", "bool"), effects
        if n == "Qc::value":
            require(a[0].t == "Qc", a)
            q = wrap(a[0].e)
            return V(f"({q}.blockHash, {q}.result)", "pair"), effects
        if m := re.fullmatch(r"std::option::Option::<(&?\w+|Box<TimeoutCert>)>::(is_some|is_none)", n):
            require(a[0].t.startswith("Opt:") or a[0].t == "OptHalt", a)
            return V(f"{wrap(a[0].e)}.{'isSome' if m[2] == 'is_some' else 'isNone'}", "bool"), effects
        if m := re.fullmatch(r"std::option::Option::<(\w+)>::as_ref", n):
            require(a[0].t.startswith("Opt:"), a)
            return a[0], effects
        if m := re.fullmatch(r"std::option::Option::<(\w+)>::iter", n):
            require(a[0].t.startswith("Opt:"), a)
            return V(f"{wrap(a[0].e)}.toList", "List:" + a[0].t[4:]), effects
        if n == "Core::config":
            require(a[0].t == "Core" and a[1].t == "u64", a)
            return V(f"{a[0].e}.config {wrap(a[1].e)}", "Opt:HeightConfig"), effects
        if n == "EpochConfig::contains":
            require(a[0].t == "EpochConfig" and a[1].t == "u64", a)
            return V(f"{wrap(a[0].e)}.contains {wrap(a[1].e)}", "bool"), effects
        if n == "Core::verifier":
            require(a[0].t == "Core" and a[1].t == "HeightConfig", a)
            return V((a[0].e, a[1].e), "Verifier"), effects
        if m := re.fullmatch(r"Verifier::<'_>::verify_(qc|tc)", n):
            require(a[0].t == "Verifier" and a[1].t == {"qc": "Qc", "tc": "TimeoutCert"}[m[1]], a)
            core, cfg = a[0].e
            return V(f"{core}.verify{m[1].capitalize()} {wrap(cfg)} {wrap(a[1].e)}", "Verified"), effects
        if n == "std::result::Result::<(), CertError>::is_ok":
            require(a[0].t == "Verified", a)
            return V(a[0].e, "bool"), effects
        if m := re.fullmatch(r"SafetyRecord::(proposal|prepare)_signature_verifies", n):
            require(a[0].t == "SafetyRecord" and a[1].t == "Crypto", a)
            return V(f"{self.core_name(a[1])}.{m[1]}SigOk {wrap(a[0].e)}", "bool"), effects
        if n == "restart::<impl Core>::record_has_round_certificates":
            require(a[0].t == "SafetyRecord", a)
            return V(f"hasRoundCertificates {wrap(a[0].e)}", "bool"), effects
        if n == "restart::<impl Core>::record_round_certificates_verify":
            require(a[0].t == "Core" and a[1].t == "SafetyRecord", a)
            return V(f"roundVerify {a[0].e} {wrap(a[1].e)}", "bool"), effects
        if m := re.fullmatch(r"std::option::Option::<&(\w+)>::(map_or|is_some_and|map_or_else)::<(?:bool, )?\{closure\}(?:, \{closure\})?>", n):
            return self.option_combinator(m[2], a), effects
        if m := re.fullmatch(r"<std::option::Iter<'_, (\w+)> as Iterator>::filter_map::<&(\w+), \{closure\}>", n):
            require(a[0].t == "List:" + m[1] and a[1].t == "closure", a)
            x = self.fresh("x")
            body = self.closure_body(a[1], [V(x, m[1])])
            return V(f"{wrap(a[0].e)}.filterMap (fun {x} => {body})", "List:" + m[2]), effects
        pair = "std::iter::Chain<std::option::Iter<'_, TimeoutCert>, std::option::IntoIter<&TimeoutCert>>"
        proposal = "std::option::Iter<'_, RecordedProposal>"
        extra = "FlatMap<" + proposal + ", " + pair + ", {closure}>"
        if n == "<std::option::Iter<'_, TimeoutCert> as Iterator>::chain::<std::option::Option<&TimeoutCert>>":
            require([x.t for x in a] == ["List:TimeoutCert", "Opt:TimeoutCert"], a)
            return V(f"{wrap(a[0].e)} ++ {wrap(a[1].e)}.toList", a[0].t), effects
        if n == "<" + proposal + " as Iterator>::flat_map::<" + pair + ", {closure}>":
            require([x.t for x in a] == ["List:RecordedProposal", "closure"], a)
            x = self.fresh("x")
            body = self.closure_body(a[1], [V(x, "RecordedProposal")])
            return V(f"{wrap(a[0].e)}.flatMap (fun {x} => {body})", "List:TimeoutCert"), effects
        if n == "<" + pair + " as Iterator>::chain::<" + extra + ">":
            require([x.t for x in a] == ["List:TimeoutCert", "List:TimeoutCert"], a)
            return V(f"{wrap(a[0].e)} ++ {wrap(a[1].e)}", a[0].t), effects
        if n == "<std::iter::Chain<" + pair + ", " + extra + "> as Iterator>::all::<{closure}>":
            require([x.t for x in a] == ["List:TimeoutCert", "closure"], a)
            x = self.fresh("c")
            body = self.closure_body(a[1], [V(x, "TimeoutCert")])
            return V(f"{wrap(a[0].e)}.all (fun {x} => {body})", "bool"), effects
        if m := re.fullmatch(r"<std::option::Iter<'_, (\w+)> as Iterator>::chain::<.+>", n):
            require(a[0].t == "List:" + m[1] and a[1].t == a[0].t, a)
            return V(f"{wrap(a[0].e)} ++ {wrap(a[1].e)}", a[0].t), effects
        if m := re.fullmatch(r"<std::iter::Chain<std::option::Iter<'_, (\w+)>, .+> as Iterator>::all::<\{closure\}>", n):
            require(a[0].t == "List:" + m[1] and a[1].t == "closure", a)
            x = self.fresh("c")
            body = self.closure_body(a[1], [V(x, m[1])])
            return V(f"{wrap(a[0].e)}.all (fun {x} => {body})", "bool"), effects
        if n == "core::slice::<impl [std::option::Option<SafetyRecord>]>::iter":
            require(a[0].t == "List:Opt:SafetyRecord", a)
            return V(a[0].e, "Iter:Opt:SafetyRecord"), effects
        if n == "<std::slice::Iter<'_, std::option::Option<SafetyRecord>> as Iterator>::flatten":
            require(a[0].t == "Iter:Opt:SafetyRecord", a)
            return V(f"{wrap(a[0].e)}.filterMap id", "Flat:SafetyRecord"), effects
        if n == "<std::iter::Flatten<std::slice::Iter<'_, std::option::Option<SafetyRecord>>> as Iterator>::find::<{closure}>":
            require(a[0].t == "Flat:SafetyRecord" and a[1].t == "closure", a)
            x = self.fresh("rec")
            body = self.closure_body(a[1], [V(x, "SafetyRecord")])
            return V(f"{wrap(a[0].e)}.find? (fun {x} => {body})", "Opt:SafetyRecord"), effects
        if self.ctx:
            return self.ctx.call(self, n, a, env, effects)
        raise Unsupported(f"{self.name}: call {name}")

    def core_name(self, crypto):
        require(crypto.t == "Crypto" and crypto.e.endswith(".crypto"), crypto)
        return crypto.e[:-len(".crypto")]

    def option_combinator(self, kind, a):
        o = a[0]
        require(o.t.startswith("Opt:"), a)
        inner = o.t[4:]
        if kind == "map_or":
            require(len(a) == 3 and a[1].t == "bool" and a[2].t == "closure", a)
            x = self.fresh("q")
            return V(f"(match {o.e} with | none => {a[1].e} | some {x} => {self.closure_body(a[2], [V(x, inner)])})", "bool")
        if kind == "is_some_and":
            require(len(a) == 2 and a[1].t == "closure", a)
            x = self.fresh("q")
            return V(f"(match {o.e} with | none => false | some {x} => {self.closure_body(a[1], [V(x, inner)])})", "bool")
        require(len(a) == 3 and a[1].t == "closure" and a[2].t == "closure", a)
        x = self.fresh("cfg")
        return V(f"(match {o.e} with | none => {self.closure_body(a[1], [])} | some {x} => {self.closure_body(a[2], [V(x, inner)])})", "bool")

    def closure_body(self, clo, params):
        _, name, caps = clo.e
        sub = Walk(self.lib, name, [V(caps, "closureEnv")] + params)
        sub.counter = self.counter
        return sub.lower()


def paren_balanced(s):
    depth = 0
    for ch in s:
        depth += ch == "("
        depth -= ch == ")"
        if depth < 0:
            return False
    return depth == 0


def payload(t, rust):
    if t.startswith("Opt:"):
        inner = t[4:]
        return {"Crypto": "Crypto"}.get(inner, inner)
    if t == "Plan":
        return "Box:SafetyRecord"
    if t == "RecordState":
        return "Bytes"
    if t == "TryResult":
        return "SafetyRecord" if rust == "Continue" else "residual"
    if t == "TryOption":
        return "u64"
    if t == "Result":
        return "Opt:SafetyRecord" if rust == "Ok" else "RecordError"
    if t == "ResultQc":
        return "Qc" if rust == "Ok" else "HaltReason"
    raise Unsupported(f"payload of {t}")


def v_pk(v):
    require(v.t == "LocalKey", v)
    return V(v.e, "Nat")


# Read the boxed crypto handle of the Core through its validity checks.
_orig_field = Walk.field


def _field(self, v, n, typ):
    if v.t == "Box:Crypto" and n == 0:
        return V(v.e, "Unique:Crypto")
    return _orig_field(self, v, n, typ)


Walk.field = _field
_orig_deref = Walk.deref


def _deref(self, v):
    if v.t == "Ptr:Crypto":
        return V(v.e, "Crypto")
    return _orig_deref(self, v)


Walk.deref = _deref


# ---------------------------------------------------------------------------
# Pure functions

PURE = [
    ("classify", "classify {σ : Type} (r : Option (Record σ)) (t : UInt64) : RestartPlan σ",
     [V("r", "Opt:SafetyRecord"), V("t", "u64")]),
    ("abstain_below", "abstainBelow {σ : Type} (p : RestartPlan σ) : UInt64", [V("p", "Plan")]),
    ("unanchored", "unanchored {σ : Type} (p : RestartPlan σ) : Bool", [V("p", "Plan")]),
    ("record", "record {σ : Type} (p : RestartPlan σ) : Option (Record σ)", [V("p", "Plan")]),
    ("local_fault", "localFault {σ : Type} (p : RestartPlan σ) : Option LocalFault", [V("p", "Plan")]),
    ("read_record", "readRecord {σ : Type} (decode : Nat → Except RecordError (Record σ)) (instanceId key : Nat)\n    (s : RecordState) : Except RecordError (Option (Record σ))",
     [V("crypto", "Crypto"), V("instanceId", "Nat"), V("key", "Nat"), V("s", "RecordState")]),
    ("recommit_candidate", "recommitCandidate {σ : Type} (records : List (Option (Record σ))) (t : UInt64) : Option (Record σ)",
     [V("records", "List:Opt:SafetyRecord"), V("t", "u64")]),
    ("record_has_round_certificates", "hasRoundCertificates {σ : Type} (r : Record σ) : Bool", [V("r", "SafetyRecord")]),
    ("record_round_certificates_verify", "roundVerify {σ : Type} (core : CoreView σ) (r : Record σ) : Bool",
     [V("core", "Core"), V("r", "SafetyRecord")]),
    ("record_matches_tip", "matchesTip {σ : Type} (core : CoreView σ) (r : Record σ) : Bool",
     [V("core", "Core"), V("r", "SafetyRecord")]),
]


def pure_program(lib, name, args):
    w = Walk(lib, name, args)
    w.counter = [0]
    return w.lower()


# Plan accessors match on `*_1`; the record read through the Box is the bound payload.
# `read_record` compares `&(record.0)` with the instance and `&(record.2)` with the key.


# ---------------------------------------------------------------------------
# `restore`: three loops lowered at their headers.

class RestoreCtx:
    """Loop headers, loop items and the observations of `Core::restore`."""

    def __init__(self, lib):
        self.lib = lib
        self.counter = [0]
        self.installed = None
        self.headers = {}
        graph = lib.graphs["restore"]
        for pc, code in graph.items():
            if re.search(r" as Iterator>::next\(", code[-1]):
                self.headers[pc] = code[-1]
        require(len(self.headers) == 3, f"restore loop headers: {sorted(self.headers)}")
        self.defs = []
        self.loop_stack = []

    # Iterator construction ------------------------------------------------
    def call(self, w, n, a, env, effects):
        if n == "std::vec::Vec::<std::option::Option<SafetyRecord>>::with_capacity":
            require(a[0].t == "len", a)
            return V("[]", "Records"), effects
        if n == "core::slice::<impl [machine::LocalKey]>::iter":
            require(a[0].t == "Keys", a)
            return V("keys", "KeyIter"), effects
        if n == "core::slice::<impl [machine::LocalKey]>::iter_mut":
            require(a[0].t == "Keys", a)
            return V("keys", "KeyIterMut"), effects
        if n == "<std::slice::Iter<'_, machine::LocalKey> as Iterator>::zip::<&[RecordState]>":
            require(a[0].t == "KeyIter" and a[1].t == "States", a)
            return V(("zip", "keys", "states"), "ReadZip"), effects
        if n == "<std::slice::IterMut<'_, machine::LocalKey> as Iterator>::zip::<std::vec::Vec<std::option::Option<SafetyRecord>>>":
            require(a[0].t == "KeyIterMut" and a[1].t == "Records", a)
            return V(("zip", "keys", a[1].e), "PlanZip"), effects
        if n in ("<Zip<std::slice::Iter<'_, machine::LocalKey>, std::slice::Iter<'_, RecordState>> as IntoIterator>::into_iter",
                 "<Zip<std::slice::IterMut<'_, machine::LocalKey>, std::vec::IntoIter<std::option::Option<SafetyRecord>>> as IntoIterator>::into_iter"):
            require(a[0].t in ("ReadZip", "PlanZip"), a)
            return a[0], effects
        if n == "<std::vec::Vec<LocalFault> as IntoIterator>::into_iter":
            require(a[0].t == "Faults", a)
            return V(("faults", a[0].e), "FaultIter"), effects
        if n == "std::vec::Vec::<LocalFault>::new":
            return V("[]", "Faults"), effects
        if n == "read_record":
            require(a[0].t == "Crypto" and a[1].t == "Nat" and a[2].t == "Nat" and a[3].t == "RecordState", a)
            return V(f"readRecord decode {a[1].e} {a[2].e} {a[3].e}", "Result"), effects
        if n == "std::vec::Vec::<std::option::Option<SafetyRecord>>::push":
            require(a[0].t == "Records", a)
            self.pending_push = a[1]
            return V("()", "unit"), effects
        if n == "Core::halt":
            require(a[0].t == "Core" and a[1].t == "HaltReason", a)
            return V("()", "unit"), effects + [f".halt {wrap(a[1].e)}"]
        if n == "recommit_candidate":
            require(a[0].t == "Records" and a[1].t == "u64", a)
            return V(f"recommitCandidate {a[0].e} {wrap(a[1].e)}", "Opt:SafetyRecord"), effects
        if n == "check_recommit":
            require([x.t for x in a] == ["Crypto", "Committee", "EpochConfig", "u64", "SafetyRecord"]
                    and a[1].e == a[2].e, a)
            return V(f"recommit {wrap(a[1].e)} {wrap(a[3].e)} {wrap(a[4].e)}", "ResultQc"), effects
        if n == "round::<impl Core>::install_commit":
            require(a[0].t == "Core" and a[1].t == "Qc" and self.installed is None, a)
            self.installed = a[1].e
            return V("()", "unit"), effects + [f".installCommit {wrap(a[1].e)}"]
        if n == "RestartPlan::classify":
            require(a[0].t == "Opt:SafetyRecord" and a[1].t == "u64", a)
            return V(f"classify {a[0].e} {wrap(a[1].e)}", "PlanVal"), effects
        if m := re.fullmatch(r"RestartPlan::(abstain_below|unanchored|record|local_fault)", n):
            require(a[0].t == "PlanVal", a)
            fn, ty = {"abstain_below": ("abstainBelow", "u64"), "unanchored": ("unanchored", "bool"),
                      "record": ("record", "Opt:SafetyRecord"), "local_fault": ("localFault", "Opt:LocalFault")}[m[1]]
            return V(f"{fn} ({a[0].e})", ty), effects
        if n == "<std::vec::Vec<LocalFault> as Extend<LocalFault>>::extend::<std::option::Option<LocalFault>>":
            require(a[0].t == "Faults" and a[1].t == "Opt:LocalFault", a)
            self.pending_extend = a[1]
            return V("()", "unit"), effects
        if n == "Core::local_fault":
            require(a[0].t == "Core" and a[1].t == "LocalFault", a)
            return V("()", "unit"), effects + [f".localFault {wrap(a[1].e)}"]
        if n == "round::<impl Core>::enter_height":
            require(a[0].t == "Core" and a[1].t == "u64" and a[2].t == "boolLit", a)
            return V("()", "unit"), effects + [f".enterHeight {wrap(a[1].e)} {a[2].e}"]
        raise Unsupported(f"restore: call {n}")

    # Loops ----------------------------------------------------------------
    def at_item(self, w, scrut, arms, env, effects, path):
        require(set(arms) == {"0", "1", "otherwise"} and w.graph[arms["otherwise"]] == ["unreachable;"], arms)
        w.lib.visited["restore"].add(arms["otherwise"])
        pc, it, it_local = self.loop_stack[-1]
        kind = it.t
        if kind == "ReadZip":
            return self.read_loop(w, pc, arms, env, effects, path)
        if kind == "PlanZip":
            return self.plan_loop(w, pc, arms, env, effects, path, it)
        if kind == "FaultIter":
            return self.fault_loop(w, pc, arms, env, effects, path, it)
        raise Unsupported(f"restore: loop over {kind}")

    def lean_effects(self, chunks):
        out, cur = [], []
        for c in chunks:
            if isinstance(c, tuple):
                if cur:
                    out.append("[" + ", ".join(cur) + "]")
                    cur = []
                out.append(c[1])
            else:
                cur.append(c)
        if cur or not out:
            out.append("[" + ", ".join(cur) + "]")
        return " ++ ".join(out)

    def read_loop(self, w, pc, arms, env, effects, path):
        k, s, acc = "k", "s", "acc"
        bindings = {("bind", repr(("item", pc)), "Some", 0): V((V(k, "LocalKey"), V(s, "RecordState")), "pair2"),
                    "_3": V(acc, "Records")}
        tree = self.walk_body(w, arms["1"], env, bindings)
        body = self.render_tree(tree, lambda leaf: f"readLoop core decode ks ss ({acc} ++ [{wrap(leaf.push.e)}])",
                                lambda leaf: f".error {self.lean_effects(leaf.effects)}")
        self.defs.append(("readLoop",
            "def readLoop {σ : Type} (core : CoreView σ) (decode : Nat → Except RecordError (Record σ)) :\n"
            "    List Nat → List RecordState → List (Option (Record σ)) → Except (List (Op σ)) (List (Option (Record σ)))\n"
            f"  | {k} :: ks, {s} :: ss, {acc} => {body}\n"
            f"  | _, _, {acc} => .ok {acc}"))
        records = self.fresh_name("records")
        ops = self.fresh_name("ops")
        exit_env = dict(env)
        exit_env["_3"] = V(records, "Records")
        rest = w.block(arms["0"], exit_env, effects, frozenset())
        require(not effects, f"effects before the read loop: {effects}")
        require(env["_1"].e == "core", env["_1"])
        return (f"(match readLoop core decode keys states [] with "
                f"| .error {ops} => {ops} | .ok {records} => {rest})")

    def plan_loop(self, w, pc, arms, env, effects, path, it):
        tip = env["_58"]
        bindings = {("bind", repr(("item", pc)), "Some", 0): V((V("i", "KeyRef"), V("r", "Opt:SafetyRecord")), "pair2"),
                    "_59": V("faults", "Faults")}
        tree = self.walk_body(w, arms["1"], env, bindings, tip_param=True)
        body = self.render_tree(tree, lambda leaf: f"classifyLoop tip ks rs (i + 1) (ops ++ {self.lean_effects(leaf.effects)}) (faults ++ {wrap(leaf.extend.e)}.toList)",
                                lambda leaf: self.fail("return inside the classification loop"))
        self.defs.append(("classifyLoop",
            "def classifyLoop {σ : Type} (tip : UInt64) :\n"
            "    List Nat → List (Option (Record σ)) → Nat → List (Op σ) → List LocalFault → List (Op σ) × List LocalFault\n"
            f"  | _ :: ks, r :: rs, i, ops, faults => {body}\n"
            "  | _, _, _, ops, faults => (ops, faults)"))
        ops, faults = self.fresh_name("ops"), self.fresh_name("faults")
        exit_env = dict(env)
        exit_env["_59"] = V(faults, "Faults")
        rest = w.block(arms["0"], exit_env, effects + [("list", ops)], frozenset())
        require(it.e[2] == "records" or it.e[2].startswith("records"), it)
        return (f"(match classifyLoop {wrap(tip.e)} keys {it.e[2]} 0 [] [] with "
                f"| ({ops}, {faults}) => {rest})")

    def fault_loop(self, w, pc, arms, env, effects, path, it):
        bindings = {("bind", repr(("item", pc)), "Some", 0): V("f", "LocalFault")}
        tree = self.walk_body(w, arms["1"], env, bindings)
        body = self.render_tree(tree, lambda leaf: f"faultLoop fs (ops ++ {self.lean_effects(leaf.effects)})",
                                lambda leaf: self.fail("return inside the fault loop"))
        self.defs.append(("faultLoop",
            "def faultLoop {σ : Type} : List LocalFault → List (Op σ) → List (Op σ)\n"
            f"  | f :: fs, ops => {body}\n"
            "  | [], ops => ops"))
        ops = self.fresh_name("ops")
        rest = w.block(arms["0"], env, effects + [("list", ops)], frozenset())
        return f"(match faultLoop {it.e[1]} [] with | {ops} => {rest})"

    def fail(self, why):
        raise Unsupported(f"restore: {why}")

    def fresh_name(self, base):
        self.counter[0] += 1
        return f"{base}{self.counter[0]}"

# Loop bodies: leaves inside a body are converted to string holes and stitched back.
def _body_leaf(self, w, kind, env, effects):
    leaf = Leaf(kind, env, effects)
    leaf.push = self.pending_push
    leaf.extend = self.pending_extend
    if self.in_body:
        self.holes.append(leaf)
        return f"\x00{len(self.holes) - 1}\x00"
    return self.effects_text(leaf)


def _effects_text(self, leaf):
    require(leaf.kind == "return", leaf.kind)
    return self.lean_effects(leaf.effects)


def _at_header(self, w, pc, env, effects):
    code = w.graph[pc]
    m = re.fullmatch(r"(_\d+) = <(.+) as Iterator>::next\(copy (_\d+)\) -> \[return: (bb\d+), unwind: bb\d+\];", code[-1])
    require(m and len(code) == 2, code)
    lhs = re.fullmatch(r"(_\d+) = &mut (_\d+);", code[0])
    require(lhs and lhs[1] == m[3], code)
    it = env[lhs[2]]
    if self.in_body:
        require(self.loop_stack and self.loop_stack[-1][0] == pc, f"restore: loop body reaches header {pc}")
        return self.leaf(w, "continue", env, effects)
    w.lib.visited["restore"].add(pc)
    expected = {"ReadZip": "Zip<std::slice::Iter<'_, machine::LocalKey>, std::slice::Iter<'_, RecordState>>",
                "PlanZip": "Zip<std::slice::IterMut<'_, machine::LocalKey>, std::vec::IntoIter<std::option::Option<SafetyRecord>>>",
                "FaultIter": "std::vec::IntoIter<LocalFault>"}
    require(expected.get(it.t) == m[2], (it, m[2]))
    env2 = dict(env)
    env2[m[1]] = V(("item", pc), "loopItem:" + it.t)
    self.loop_stack.append((pc, it, lhs[2]))
    try:
        nxt = w.graph[m[4]]
        w.lib.visited["restore"].add(m[4])
        d = re.fullmatch(r"(_\d+) = discriminant\((_\d+)\);", nxt[0])
        require(len(nxt) == 2 and d and d[2] == m[1], nxt)
        s = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[(.+)\];", nxt[1])
        require(s and s[1] == d[1], nxt)
        arms = dict(x.split(": ") for x in s[2].split(", "))
        return self.at_item(w, env2[m[1]], arms, env2, effects, frozenset())
    finally:
        self.loop_stack.pop()


def _walk_body(self, w, target, env, bindings, tip_param=False):
    env = dict(env)
    env.update(bindings)
    if tip_param:
        env["_58"] = V("tip", "u64")
    require(not self.in_body, "nested loop body")
    self.holes, self.in_body = [], True
    self.pending_push = self.pending_extend = None
    try:
        text = w.block(target, env, [], frozenset())
    finally:
        self.in_body = False
    holes, self.holes = self.holes, []
    require(isinstance(text, str), text)
    return (text, holes)


def _render_tree(self, tree, on_continue, on_return):
    text, holes = tree
    def fill(m):
        leaf = holes[int(m[1])]
        return on_continue(leaf) if leaf.kind == "continue" else on_return(leaf)
    out = re.sub(r"\x00(\d+)\x00", fill, text)
    require("\x00" not in out, out)
    return out


RestoreCtx.leaf = _body_leaf
RestoreCtx.effects_text = _effects_text
RestoreCtx.at_header = _at_header
RestoreCtx.walk_body = _walk_body
RestoreCtx.render_tree = _render_tree
_orig_init = RestoreCtx.__init__


def _init(self, lib):
    _orig_init(self, lib)
    self.holes, self.in_body = [], False
    self.pending_push = self.pending_extend = None


RestoreCtx.__init__ = _init


def restore_program(lib):
    ctx = RestoreCtx(lib)
    w = Walk(lib, "restore", [V("core", "Core"), V("states", "States")], ctx)
    orig_read = w.read

    def read(s, env, _orig=orig_read):
        if re.fullmatch(r"PtrMetadata\((?:copy )?_2\)", s):
            return V("states.length", "len")
        return _orig(s, env)

    w.read = read
    orig_rhs = w.rhs

    def rhs(s, env, _orig=orig_rhs):
        if s == "PtrMetadata(copy _2)":
            return V("states.length", "len")
        v = _orig(s, env)
        return v

    w.rhs = rhs
    text = w.lower()
    require(isinstance(text, str), text)
    # A loop reached along several paths must lower to one definition.
    unique = {}
    for name, d in ctx.defs:
        require(unique.setdefault(name, d) == d, f"{name} differs between paths")
    require(sorted(unique) == ["classifyLoop", "faultLoop", "readLoop"], f"loop definitions: {sorted(unique)}")
    return list(unique.items()), text


# Loop items: tuple payloads are read component-wise.
_orig_variant = Walk.variant


def _variant(self, v, tag, index, env):
    if isinstance(v.e, tuple) and v.e and v.e[0] == "item":
        key = ("bind", repr(v.e), tag, index)
        require(key in env, f"{self.name}: loop item {tag} outside the body")
        return env[key]
    return _orig_variant(self, v, tag, index, env)


Walk.variant = _variant
_orig_field2 = Walk.field


def _field2(self, v, n, typ):
    if v.t == "pair2":
        require(n in (0, 1), (v, n))
        return v.e[n]
    if v.t == "KeyRef":
        raise Unsupported(f"{self.name}: read of LocalKey field {n} in the classification loop")
    return _field3(self, v, n, typ)


def _field3(self, v, n, typ):
    return _orig_field2(self, v, n, typ)


Walk.field = _field2


# ---------------------------------------------------------------------------
# Lean output

PREAMBLE = """import Sumeragi.TipWindow

/-! Generated by `scripts/formal/sumeragi_restore_mir.py` from the reducer's
dev-profile MIR. Do not edit.

`Core::restore` and the pure helpers it and `restore_round` call. The record's
signing payload (`proposal_signature`, `prepare`, `prepare_signature`, `first_prepare`) is not
read by these functions except through the signature observations of
`CoreView`; it is the type parameter `σ`. -/
namespace Sumeragi.CompiledRestore
open TipWindow (sat)

inductive VoteKind where
  | prepare
  | commit
  deriving DecidableEq, Repr

/-- `message::Qc`: the fields this fragment reads. -/
structure Qc where
  kind : VoteKind
  height : UInt64
  view : UInt64
  blockHash : Nat
  result : Nat
  deriving DecidableEq, Repr

/-- `message::TimeoutCert`: the fields this fragment reads. -/
structure Tc where
  height : UInt64
  view : UInt64
  deriving DecidableEq, Repr

structure RecordedProposal where
  view : UInt64
  justify : Option Tc
  exclusion : Option Tc
  deriving DecidableEq, Repr

structure RecordedTimeout where
  view : UInt64
  highPqc : Option Qc
  deriving DecidableEq, Repr

/-- `safety::SafetyRecord` with the fields read here in Rust order; `signing`
holds `proposal_signature`, `prepare`, `prepare_signature` and `first_prepare`. -/
structure Record (σ : Type) where
  instanceId : Nat
  epoch : Nat
  key : Nat
  height : UInt64
  parentCommitQc : Option Qc
  proposal : Option RecordedProposal
  timeout : Option RecordedTimeout
  lock : Option Qc
  highTc : Option Tc
  alternateTc : Option Tc
  signing : σ
  deriving DecidableEq, Repr

inductive RecordState where
  | present (bytes : Nat)
  | absent
  deriving DecidableEq, Repr

inductive RecordError where
  | wrongInstance
  | wrongKey
  | decode (code : Nat)
  deriving DecidableEq, Repr

inductive RestartPlan (σ : Type) where
  | unanchored
  | past
  | resume (r : Record σ)
  | ahead (r : Record σ)
  deriving DecidableEq, Repr

inductive LocalFault where
  | recordMissing
  | storeBehindRecord (height : UInt64)
  deriving DecidableEq, Repr

inductive HaltReason where
  | safetyRecordCorrupt
  | safetyRecordInconsistent
  | other (code : Nat)
  deriving DecidableEq, Repr

/-- `types::HeightConfig` as read here: the epoch id and coverage of its
`EpochConfig`; `committee` is the configuration itself. -/
structure Cfg where
  epochId : Nat
  contains : UInt64 → Bool

/-- The `&Core` reads of the startup path. `config` is `Core::config`, the
verifiers are `Core::verifier(cfg).verify_qc/verify_tc(..).is_ok()`, and the
signature checks are `SafetyRecord::{prepare,proposal}_signature_verifies`. -/
structure CoreView (σ : Type) where
  crypto : Unit
  instanceId : Nat
  genesis : UInt64
  height : UInt64
  cfg : Cfg
  tipHeight : UInt64
  tipHash : Nat
  tipResult : Nat
  config : UInt64 → Option Cfg
  verifyQc : Cfg → Qc → Bool
  verifyTc : Cfg → Tc → Bool
  prepareSigOk : Record σ → Bool
  proposalSigOk : Record σ → Bool
  /-- The result of repeating `SafetyRecord::check_consistency` on this record. -/
  consistent : Record σ → Bool

/-- `u64::checked_add`. -/
def checkedAdd (a b : UInt64) : Option UInt64 :=
  if a.toNat + b.toNat < 2 ^ 64 then some (a + b) else none

/-- Effects of `Core::restore` in program order. `halt` is `Core::halt` (it
writes only `halted` and the action queue), `localFault` is `Core::local_fault`
(it pushes one action), `installCommit` is `round::install_commit`. -/
inductive Op (σ : Type) where
  | halt (reason : HaltReason)
  | installCommit (qc : Qc)
  | setAbstain (slot : Nat) (floor : UInt64)
  | setUnanchored (slot : Nat) (flag : Bool)
  | setRestore (slot : Nat) (record : Option (Record σ))
  | localFault (fault : LocalFault)
  | enterHeight (height : UInt64) (late : Bool)
  deriving DecidableEq, Repr
"""


def drop_unused(text):
    """Pattern variables are fresh; one occurrence means the arm does not use it."""
    counts = {}
    for name in re.findall(r"\b([a-z]+\d+)\b", text):
        counts[name] = counts.get(name, 0) + 1
    return re.sub(r"(\| (?:\.\w+|some)) ([a-z]+\d+) =>",
                  lambda m: f"{m[1]} _ =>" if counts[m[2]] == 1 else m[0], text)


def generate(mir):
    lib = Library(mir)
    out = [PREAMBLE]
    for name, header, args in PURE:
        body = pure_program(lib, name, args)
        out.append(f"def {header} :=\n  {drop_unused(body)}\n")
    defs, text = restore_program(lib)
    order = {"readLoop": 0, "classifyLoop": 1, "faultLoop": 2}
    for name, d in sorted(defs, key=lambda x: order[x[0]]):
        out.append(drop_unused(d) + "\n")
    out.append("/-- `Core::restore(states)`: `keys` are the `LocalKey.pk` values in order,\n"
               "`recommit` is `check_recommit` with the configuration of `tip + 1`, and\n"
               "`install` gives the tip height and `halted` after `install_commit`. -/\n"
               "def restore {σ : Type} (core : CoreView σ) (decode : Nat → Except RecordError (Record σ))\n"
               "    (keys : List Nat) (states : List RecordState)\n"
               "    (recommit : Cfg → UInt64 → Record σ → Except HaltReason Qc)\n"
               "    (install : Qc → UInt64 × Option HaltReason) : List (Op σ) :=\n"
               f"  {drop_unused(text)}\n")
    lib.audit()
    out.append("end Sumeragi.CompiledRestore\n")
    return "\n".join(out)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path)
    args = parser.parse_args(argv)
    mir = args.mir.read_text(encoding="utf-8") if args.mir else reducer.compile_mir()
    text = generate(mir)
    if args.write:
        OUTPUT.write_text(text, encoding="utf-8")
    if args.check:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else ""
        if current != text:
            print(f"{OUTPUT} is stale", file=sys.stderr)
            return 1
    if not args.write and not args.check:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
