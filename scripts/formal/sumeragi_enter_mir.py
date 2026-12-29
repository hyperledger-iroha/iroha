"""Lower the normal entry, key selection and restore paths of the production reducer MIR.

Symbolic registers carry Lean terms or named references. The two iterator backedges
are lowered at their headers, separately from the per-element paths. Cleanup glue is
checked for known ownership operations and valid targets, outside the normal result.
"""
from __future__ import annotations

import argparse
import itertools
import json
import re
from pathlib import Path
from dataclasses import dataclass

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
import sumeragi_reducer_mir as reducer
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledEnterProgram.lean"
ROUND_PATH = "crates/iroha_sumeragi/src/machine/round.rs"
CORE_PATH = "crates/iroha_sumeragi/src/machine/mod.rs"
INTAKE_PATH = "crates/iroha_sumeragi/src/machine/intake.rs"
VOTES_PATH = "crates/iroha_sumeragi/src/machine/votes.rs"
TYPES_PATH = "crates/iroha_sumeragi/src/types.rs"


def require(test, detail):
    if not test:
        raise Unsupported(f"unsupported height-entry MIR: {detail}")


def source_fields(name, path):
    body = mask_rust_comments(rust_item(f"{path}::struct {name} {{")[2])
    rows = body[body.index("{") + 1:body.rindex("}")].strip().splitlines()
    names = []
    for row in rows:
        if row.strip():
            m = re.fullmatch(r"\s*(?:pub )?(\w+): [^;]+,\s*", row)
            require(m and m[1] not in names, row)
            names.append(m[1])
    return {k: i for i, k in enumerate(names)}


def part(s):
    """Split MIR operand lists without splitting nested types, tuples or captures."""
    parts, stack, last = [], [], 0
    for i, ch in enumerate(s):
        if ch in "<([{":
            stack.append(ch)
        elif ch in ">)]}":
            require(stack and "<([{".index(stack.pop()) == ">)]}".index(ch), s)
        elif ch == "," and not stack:
            parts.append(s[last:i].strip())
            last = i + 1
    require(not stack, s)
    return parts + ([s[last:].strip()] if s[last:].strip() else [])


def checked_graph(body):
    rows = blocks(body.replace(" (cleanup): {", ": {"))
    cleanup = set(re.findall(r"^    (bb\d+) \(cleanup\):", body, re.M))
    for pc, code in rows.items():
        for line in code:
            if pc in cleanup:
                # Drop, restore a moved-out field, consult a drop flag, or resume unwinding.
                require(re.fullmatch(r"resume;|goto -> bb\d+;|drop\((?:_\d+|\(\(_\d+ as Some\)\.0: [\w:]+\))\) -> \[return: bb\d+, unwind terminate\(cleanup\)\];|switchInt\((?:copy|move) _\d+\) -> \[(?:\d+: bb\d+, )+otherwise: bb\d+\];|_\d+ = discriminant\(_\d+\);|\(\(\*_\d+\)\.\d+: [\w:<>, ()]+\) = (?:move|copy) _\d+;", line), (pc, line))
            if " -> " in line:
                targets = re.findall(r"\bbb\d+\b", line.rsplit(" -> ",1)[1])
                require(all(t in rows for t in targets), line)
                if pc in cleanup:
                    require(all(t in cleanup for t in targets), line)
    reachable = {"bb0"}
    work = ["bb0"]
    while work:
        current = work.pop()
        edges = set(re.findall(r"\bbb\d+\b", rows[current][-1].rsplit(" -> ", 1)[-1]))
        for edge in edges - reachable:
            work.append(edge)
        reachable.update(edges)
    require(reachable == rows.keys(), f"unreachable blocks: {set(rows) - reachable}")
    return {k: v for k, v in rows.items() if k not in cleanup}


def lean_if(cond, yes, no):
    if yes == no:
        return yes
    if cond in ("true", "false"):
        return yes if cond == "true" else no
    return f"(if {cond} then {yes} else {no})"


class Functions:
    def __init__(self, mir):
        self.items = {}
        self.closures = {}
        self.layouts = {n: fields(mir, n) for n in ("Core", "Tip", "HeightConfig", "Me", "SafetyRecord")}
        for n, path in [("EpochConfig", TYPES_PATH), ("LocalKey", CORE_PATH)]:
            self.layouts[n] = source_fields(n, path)
        for m in re.finditer(r"^fn [\w:]*<impl at ([^:]+):[\d: ]+>::(\w+(?:::\{closure#\d+\})*)\((.*)\) -> ([^\n]+) \{$", mir, re.M):
            path, name, args, result = m.groups()
            root = name.split("::")[0]
            if (path, root) not in {(ROUND_PATH, n) for n in ("enter_height", "take_restore", "select_keys", "prune_probe")} | {(INTAKE_PATH, "check_anchoring"), (CORE_PATH, "prune_bodies"), (CORE_PATH, "any_unanchored"), (VOTES_PATH, "new")} | {(CORE_PATH, "signer"), (CORE_PATH, "config"), (TYPES_PATH, "ready"), (TYPES_PATH, "contains")}:
                continue
            if root == "new" and result != "Pools":
                continue
            if root == "ready" and args != "_1: &ConfigSlot":
                continue
            if root == "contains" and args != "_1: &EpochConfig, _2: u64":
                continue
            expected = {"enter_height": ("_1: &mut Core, _2: u64, _3: bool", "()"),
                        "select_keys": ("_1: &mut Core", "()"),
                        "take_restore": ("_1: &mut Core", "std::option::Option<SafetyRecord>"),
                        "contains": ("_1: &EpochConfig, _2: u64", "bool"),
                        "config": ("_1: &Core, _2: u64", "std::option::Option<&HeightConfig>"),
                        "prune_probe": ("_1: &mut Core", "()"),
                        "prune_bodies": ("_1: &mut Core", "()"),
                        "check_anchoring": ("_1: &mut Core", "()"),
                        "any_unanchored": ("_1: &Core", "bool"),
                        "new": ("_1: usize", "Pools"),
                        "ready": ("_1: &ConfigSlot", "std::option::Option<&HeightConfig>"),
                        "signer": ("_1: &Core", "std::option::Option<Me>")}
            if name == root:
                require((args, result) == expected[root], (name, args, result))
            end = mir.find("\n}", m.end())
            require(end > 0 and name not in self.items, name)
            self.items[name] = checked_graph(mir[m.start():end + 2])
            if "::" in name:
                token = re.search(r"\{closure@[^}]+\}", args)
                require(token and token[0] not in self.closures, args)
                self.closures[token[0]] = name
        self.visited = {n: set() for n in self.items}

    def closure(self, token):
        require(token in self.closures, token)
        return self.closures[token]

    def audit(self):
        for name, graph in self.items.items():
            for k in set(graph) - self.visited[name]:
                require(graph[k] == ["unreachable;"], f"uninterpreted {name} {k} {graph[k]}")


# Symbolic expression tree. Only the operand shapes used by these routines are accepted.
def term(op, *args):
    return (op, *args)


def fstr(v):
    if isinstance(v, tuple):
        return v[0] + "(" + ", ".join(map(fstr, v[1:])) + ")"
    return str(v)


def proj(v, i):
    if isinstance(v, tuple) and v[0] in ("tuple", "closureEnv"):
        require(i + 1 < len(v), (v, i))
        return v[i+1]
    return term("field", v, i)


# Normal paths are enumerated with symbolic data. A bool or enum decision is supplied
# by the caller only for the expression actually branched on, never by block number.
class Trace:
    def __init__(self, lib, name, args, decide, call, ret=None):
        self.lib, self.name = lib, name
        self.reg = dict(zip((f"_{i}" for i in range(1, len(args)+1)), args))
        self.decide, self.call, self.ret = decide, call, ret
        self.writes, self.effects = {}, []
        self.graph = lib.items[name]

    def variant(self, tag, obj, index):
        return term(tag, obj, index)

    def read(self, s):
        s = re.sub(r"^(?:no_retag copy |copy |move |&mut |&|const )", "", s)
        if s in self.reg:
            return self.reg[s]
        if s in ("true", "false", "ConfigSlot::ready"):
            return s
        if m := re.fullmatch(r"(\d+)_(?:usize|u64|u32|u8)", s):
            return m[1]
        if m := re.fullmatch(r"\(\*(.+)\)|\*(_\d+)", s):
            return self.read(m[1] or m[2])
        if m := re.fullmatch(r"ZeroSized: (\{closure@[^}]+\})", s):
            return term("closure", self.lib.closure(m[1]))
        if m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", s):
            base, n, typ = m[1], int(m[2]), m[3]
            if v := re.fullmatch(r"\((.+) as (Some|Continue|Key|Ready)\)", base):
                return self.variant(v[2], self.read(v[1]), n)
            obj = self.read(base)
            owner = {"self":"Core", "config":"HeightConfig", "core.tip":"Tip",
                     "epoch":"EpochConfig", "meValue":"Me", "k":"LocalKey",
                     "record":"SafetyRecord", "core.cfg":"HeightConfig"}.get(obj)
            if owner:
                layout = self.lib.layouts[owner]
                field = next((k for k, idx in layout.items() if n == idx), None)
                require(field is not None, (owner, n))
                if owner == "Core":
                    return "core." + field
                return term("attr", obj, field)
            return proj(obj, n)
        if m := re.fullmatch(r"<types::(EpochConfig|EpochId) as std::mem::SizedTypeProperties>::(ALIGN|SIZE)", s):
            return m[2]
        if s == 'b"\\x10entering height \\xc0\\x0e with applied \\xc0\\x00"':
            return "fmtHeight"
        if re.fullmatch(r"std::option::Option::<[\w:&<>]+>::None", s):
            return "none"
        raise Unsupported(f"{self.name}: unknown operand {s}")

    def rhs(self, s):
        if m := re.fullmatch(r"Pools \{ n: (.+), slots: (.+) \}", s):
            return term("pool",self.read(m[1]),self.read(m[2]))
        if m := re.fullmatch(r"(\{closure@[^}]+\}) \{ (\w+): (.+) \}", s):
            return term("closure", self.lib.closure(m[1]), self.read(m[3]))
        if m := re.fullmatch(r"(?:copy|move) (.+) as \*const types::EpochConfig \(BoxDerefTransmute\)", s):
            obj = self.read(m[1])
            require(obj in (proj(term("attr","config","epoch"),0),proj(term("attr","core.cfg","epoch"),0)), obj)
            return "epoch"
        if m := re.fullmatch(r"copy (.+) as (?:\*const \(\) \(PtrToPtr\)|usize \(Transmute\))", s):
            obj = self.read(m[1])
            require(obj in ("epoch", "ptr"), s)
            return "ptr" if "PtrToPtr" in s else "addr"
        if m := re.fullmatch(r"(Eq|Gt|Lt|Ge|Le|Not|Ne|Sub|BitAnd|MulWithOverflow|discriminant)\((.*)\)", s):
            return term(m[1], *(self.read(x) for x in part(m[2])))
        if s.startswith("(move ") or s.startswith("(copy ") or s.startswith("[move "):
            return term("tuple", *(self.read(x) for x in part(s[1:-1])))
        if m := re.fullmatch(r"std::option::Option::<[^;]+>::Some\((.+)\)", s):
            return term("some", self.read(m[1]))
        if s.startswith("Me { ") and s.endswith(" }"):
            args = [x.partition(": ") for x in part(s[5:-2])]
            require([x[0] for x in args] == ["slot","index","signs"], s)
            return term("me", *(self.read(x[2]) for x in args))
        if m := re.fullmatch(r"LocalFault::KeyConflict \{ height: (.+) \}", s):
            return term("conflict", self.read(m[1]))
        if s == "HaltReason::SafetyRecordInconsistent":
            return "inconsistent"
        return self.read(s)

    def run(self):
        pc, visited = "bb0", set()
        while True:
            if pc in visited and pc in getattr(self, "loops", {}):
                return self.loops[pc]
            require(pc in self.graph and pc not in visited, f"unexpected backedge {self.name}:{pc}")
            self.pc = pc
            visited.add(pc)
            self.lib.visited[self.name].add(pc)
            code = self.graph[pc]
            for row in code[:-1]:
                m = re.fullmatch(r"(.+?) = (.+);", row)
                require(m, row)
                value = self.rhs(m[2])
                if re.fullmatch(r"_\d+", m[1]):
                    self.reg[m[1]] = value
                else:
                    field = self.read(m[1])
                    self.writes[field] = value
                    self.effects.append(("write", field, value))
            op = code[-1]
            if op == "return;":
                return self.reg.get("_0", "unit")
            if m := re.fullmatch(r"goto -> (bb\d+);", op):
                pc = m[1]
                continue
            if m := re.fullmatch(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
                self.read(m[1])
                pc = m[2]
                continue
            if m := re.fullmatch(r"switchInt\(([^)]+)\) -> \[(.+)\];", op):
                v = self.read(m[1])
                arms = dict(x.split(": ") for x in m[2].split(", "))
                require("otherwise" in arms and len(arms) == len(m[2].split(", ")), op)
                n = self.decide(v) if v not in ("true", "false") else v == "true"
                pc = arms.get(str(int(n)), arms["otherwise"])
                continue
            if m := re.fullmatch(r'assert\((.+?), "([^"]+)"(.*?)\) -> \[success: (bb\d+), unwind(?:: bb\d+| unreachable)\];', op):
                arg = self.read(m[1].removeprefix("!"))
                extra = [self.read(x) for x in part(m[3].removeprefix(", "))]
                if m[2].startswith("misaligned"):
                    require(arg == term("Eq",term("BitAnd","addr",term("Sub","ALIGN","1")),"0") and extra == ["ALIGN","addr"], op)
                elif m[2] in ("null reference produced","null pointer dereference occurred"):
                    require(arg in (term("Not",term("BitAnd",term("Eq","addr","0"),"true")),
                                    term("Not",term("BitAnd",term("Eq","addr","0"),term("Ne","SIZE","0")))) and not extra, op)
                else:
                    require(m[1].startswith("!") and m[2] == "attempt to compute `{} * {}`, which would overflow"
                            and arg == proj(term("MulWithOverflow", *extra),1), op)
                pc = m[4]
                continue
            if m := re.fullmatch(r"_\d+ = panic_fmt\((.+)\) -> bb\d+;", op):
                require(self.read(m[1]) == "fmtArgs", op)
                return "panic"
            if m := re.fullmatch(r"(_\d+) = (.+)\((.*?)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
                name = m[2]
                # Locate the opening paren of the call after the type arguments.
                # The greedy regex can land inside tuple-typed operands.
                split = re.search(r"\((?=(?:move |copy |const |ConfigSlot::ready\)|\) -> ))", op)
                require(split, op)
                name = op[op.index(" = ") + 3:split.start()]
                args = op[split.end():op.rindex(") -> ")]
                actual = [self.read(x) for x in part(args)]
                self.reg[m[1]] = self.call(self, name, actual)
                if self.reg[m[1]] == "loopBoundary":
                    return "loopBoundary"
                pc = m[4]
                continue
            raise Unsupported(f"{self.name} {pc}: {op}")


def application(lib, name, args, decide, call):
    run = Trace(lib, name, args, decide, call)
    val = run.run()
    require(not run.effects, (name, run.effects))
    return val


def impossible(*args):
    raise Unsupported(f"unexpected entry operation: {args}")


def args_are(actual, *allowed):
    require(tuple(actual) == allowed, (actual, allowed))


def closure_name(lib, name):
    return re.sub(r"\{closure@[^}]+\}", lambda m: lib.closure(m[0]), name)


def option_unwrap(self, tag, obj, index):
    if tag == "Some" and index == 0:
        if obj == "configLookup":
            return "config"
        if obj == "restoreResult":
            return "restored"
        if obj == "newTopo?":
            return "newTopo"
    return term(tag, obj, index)


def entry_call(st, name, a):
    name = closure_name(st.lib, name)
    # Value operations and unobserved library drop/clone share the register value.
    simple = {
        "Core::config": (("self","target"), "configLookup"),
        "std::option::Option::<&HeightConfig>::cloned": (("configLookup",), "configLookup"),
        "EpochConfig::contains": (("epoch","target"), "covers"),
        "Topology::height": (("core.topo",), "topoHeight"),
        "core::num::<impl u64>::saturating_add": (("core.applied", "2"), "debugLimit"),
        "core::num::<impl u64>::saturating_sub": None,
        "std::option::Option::<Topology>::as_ref": (("parentTopo?",), "parentTopo?"),
        "<Mine as Default>::default": ((), "defaultMine"),
        "Committee::n": ((term("attr","config","committee"),), "n"),
        "Pools::new": (("n",), "emptyPools"),
        "std::vec::from_elem::<std::option::Option<TimeoutVote>>": (("none","n"), "emptyTimeouts"),
        "Topology::round": (("core.topo","0"), "initialRound"),
        "std::option::Option::<HaltReason>::is_some": (("core.halted",), "halted"),
        "Arguments::<'_>::new::<35, 2>": (("fmtHeight",term("tuple","display","display")), "fmtArgs"),
    }
    if name == "core::num::<impl u64>::saturating_sub":
        require(a[0] in (term("attr", "epoch", "first_height"), term("attr","core.tip","height")) and a[1:] == ["1"], a)
        return "parentLimit" if a[0][2] == "first_height" else "floor"
    if name in simple:
        expected, result = simple[name]
        args_are(a, *expected)
        return result
    if name == "core::fmt::rt::Argument::<'_>::new_display::<u64>":
        require(a in (["target"],["core.applied"]), a)
        return "display"
    if name == "round::<impl Core>::topology_of":
        require(a in (["self","target"],["self",term("attr","core.tip","height")]), a)
        return "newTopo?" if a[1] == "target" else "parentTopo?"
    if name == "std::option::Option::<&Topology>::map_or::<u8, enter_height::{closure#0}>":
        require(a[0] in ("parentTopo?",term("some","core.topo")), a)
        args_are(a[1:], "0", term("closure","enter_height::{closure#0}",term("attr","core.tip","commit_qc")))
        return "reconstructedHint" if a[0] == "parentTopo?" else "currentHint"
    if name == "BTreeMap::<u64, ConfigSlot>::retain::<enter_height::{closure#1}>":
        args_are(a, "core.configs",term("closure","enter_height::{closure#1}","floor"))
        st.effects.append(("call","retain_configs"))
        return "unit"
    mut = {"BTreeMap::<types::PublicKey, u64>::clear":("control_received","clear_control_received"),
           "BTreeSet::<(u64, u32)>::clear":("answered","clear_answered"),
           "BTreeMap::<Hash32, ExecState>::clear":("exec","clear_exec"),
           "BTreeSet::<EvKey>::clear":("reported","clear_reported")}
    if name in mut:
        field, effect = mut[name]
        args_are(a,"core."+field)
        st.effects.append(("call", effect))
        return "unit"
    if name == "CertCache::reset":
        args_are(a,"core.cert_cache",proj(term("MulWithOverflow","4","n"),0))
        st.effects.append(("call","reset_cert_cache"))
        return "unit"
    calls = {"round::<impl Core>::"+p:p for p in ("reset_view","update_t_max","prune_probe","select_keys","take_restore")}
    calls.update({"Core::prune_bodies":"prune_bodies", "propose::<impl Core>::propose":"propose",
                  "restart::<impl Core>::restore_round":"restore_round"})
    require(name in calls, name)
    args_are(a, *(("self","restored") if calls[name] == "restore_round" else ("self",)))
    st.effects.append(("call", calls[name]))
    return "restoreResult" if calls[name] == "take_restore" else "unit"


def tree(keys, leaves):
    """Render a truth table as a reduced conditional term."""
    if not keys:
        return leaves[()]
    def branch(b):
        return tree(keys[1:], {k[1:]: v for k, v in leaves.items() if k[0] == b})
    return lean_if(keys[0], branch(True), branch(False))


def values(keys):
    return itertools.product((False,True), repeat=len(keys))


def show_ops(ops):
    result = []
    for op, *args in ops:
        if op == "write":
            field, value = args
            require(isinstance(field, str) and field.startswith("core."), field)
            result.append(".write " + json.dumps(field[5:]) + " " + json.dumps(fstr(value)))
        else:
            result.append(".call " + json.dumps(args[0]))
    return "[" + ", ".join(result) + "]"


def entry_functions(lib):
    # Bind a lookup at the actual target to ConfigSlot::ready and check both
    # source discriminants. The input slot is the one returned by this map get.
    from sumeragi_plan_validation_mir import tags
    config_tags = tags(rust_item(TYPES_PATH + "::pub enum ConfigSlot {")[2])
    for tag, expected in zip(config_tags, (term("some",term("Ready","slot",0)), "none")):
        def variant(value):
            require(value == term("discriminant", "slot"), value)
            return tag
        actual = application(lib, "ready", ["slot"], variant, impossible)
        require(actual == expected, (tag, actual))
    def lookup(st, name, args):
        if name == "BTreeMap::<u64, ConfigSlot>::get::<u64>":
            args_are(args, "core.configs", "target")
            return "lookup"
        require(name == "std::option::Option::<&ConfigSlot>::and_then::<&HeightConfig, for<'a> fn(&'a ConfigSlot) -> std::option::Option<&'a HeightConfig> {ConfigSlot::ready}>", name)
        args_are(args, "lookup", "ConfigSlot::ready")
        return "configLookup"
    require(application(lib, "config", ["self", "target"], impossible, lookup) == "configLookup", "config result")
    # Derive the interval testing expression from the epoch callee.
    cmp = {term("Le",term("attr","epoch","first_height"),"target"):"(epoch.first ≤ target)",
           term("Le","target",term("attr","epoch","last_height")):"(target ≤ epoch.last)",
           term("Lt",term("attr","epoch","first_height"),term("attr","epoch","last_height")):"(epoch.first < epoch.last)"}
    guards = list(cmp)
    covers = {}
    for vs in values(guards):
        env = dict(zip(guards,vs))
        val = application(lib,"contains",["epoch","target"],lambda x: env[x], impossible)
        covers[vs] = cmp[val] if val in cmp else val
    covers = tree([cmp[x] for x in guards],covers)
    # Check both higher-order callbacks, including the filter predicate that owns retention.
    def leaf_call(st,n,a):
        if n == "std::option::Option::<Qc>::as_ref":
            args_are(a,"parentQC")
            return "parentQC"
        require(n == "initial_stage",n)
        args_are(a,"parent","parentQC")
        return "hint"
    hint = application(lib,"enter_height::{closure#0}",[term("closureEnv","parentQC"),"parent"],impossible,leaf_call)
    require(hint == "hint", hint)
    keep = application(lib,"enter_height::{closure#1}",[term("closureEnv","floor"),"key","slot"],impossible,impossible)
    require(keep == term("Ge","key","floor"), keep)
    decisions = {
        term("discriminant","configLookup"):"ready", "covers":"contains epoch target",
        term("Gt",term("attr","epoch","first_height"),"core.genesis"):"genesis < epoch.first",
        term("Lt","core.applied","parentLimit"):"applied.toNat < epoch.first.toNat - 1",
        term("Le","target","debugLimit"):"target ≤ TipWindow.sat applied 2",
        term("Eq","topoHeight",term("attr","core.tip","height")):"sameParent",
        term("discriminant","newTopo?"):"hasTopology", "halted":"halted",
        term("discriminant","restoreResult"):"hasRestore"}
    ds = list(decisions.values())
    # Cache paths by the branch inputs actually inspected on that path. The
    # truth table still covers every assignment without replaying ignored inputs.
    replay = []
    gate, body = {}, {}
    for vs in values(ds):
        env = dict(zip(decisions,vs))
        cached = next(((v, r) for guards, v, r in replay if all(env[g] == bit for g, bit in guards.items())), None)
        if cached is None:
            used = {}
            def choose_guard(x):
                used[x] = env[x]
                return used[x]
            run = Trace(lib,"enter_height",["self","target","late"],choose_guard,entry_call)
            run.variant = lambda t,o,i: option_unwrap(run,t,o,i)
            val = run.run()
            replay.append((used,val,run))
        else:
            val,run = cached
        if val == "panic":
            require(not run.effects, run.effects)
            result = ".panic"
        elif run.effects == [("write","core.awaiting","true")]:
            result = ".wait"
        else:
            require(val == "unit" and ("call","take_restore") in run.effects, run.effects)
            k, ops = vs[5:], show_ops(run.effects)
            require(k not in body or body[k] == ops, k)
            body[k] = ops
            result = ".admitted"
        require(vs[:5] not in gate or gate[vs[:5]] == result, vs)
        gate[vs[:5]] = result
    miss = tree(ds[1:5],{k[1:]:v for k,v in gate.items() if not k[0]})
    found = tree(ds[1:5],{k[1:]:v for k,v in gate.items() if k[0]})
    # Share the prefix, topology update and tail across cases. These fragments are
    # split from symbolic paths, including every original assignment and call.
    raw = {k:v[1:-1].split(", ") for k,v in body.items()}
    # Emit lane choices as a list expression; use structural sharing of common heads.
    def op_tree(keys, rows):
        lists=list(rows.values())
        i=0
        while all(len(xs)>i and xs[i]==lists[0][i] for xs in lists):
            i+=1
        prefix=lists[0][:i]
        if all(xs == prefix for xs in lists):
            return "["+", ".join(prefix)+"]"
        j=0
        while all(len(xs)-i>j and xs[-1-j]==lists[0][-1-j] for xs in lists):
            j+=1
        tail=lists[0][-j:] if j else []
        inner={k:v[i:len(v)-j] for k,v in rows.items()}
        require(keys, inner)
        arms=[op_tree(keys[1:],{k[1:]:v for k,v in inner.items() if k[0]==b}) for b in (True,False)]
        parts=(["["+", ".join(prefix)+"]"] if prefix else [])+[lean_if(keys[0],*arms)]+(["["+", ".join(tail)+"]"] if tail else [])
        return "("+" ++ ".join(parts)+")"
    return f"""def contains (epoch : AppliedNotice.Epoch) (target : UInt64) : Bool :=
  {covers}

inductive Gate where
  | wait | panic | admitted
  deriving DecidableEq, Repr

def gate (applied genesis target : UInt64) (slot : Option AppliedNotice.Slot) : Gate :=
  match slot with
  | some (.ready c) =>
    let epoch := c.epoch
    {found}
  | _ => {miss}

inductive Op where
  | write (field value : String)
  | call (name : String)
  | panic
  deriving DecidableEq, Repr

def entryOps (sameParent hasTopology halted hasRestore : Bool) : List Op :=
  {op_tree(ds[5:],raw)}
"""


KEY_TYPES = """structure Record where
  height : UInt64
  value : Nat
  deriving DecidableEq, Repr

structure Key where
  pk : Nat
  configured : Bool
  abstain : UInt64
  unanchored : Bool
  restore : Option Record
  deriving DecidableEq, Repr

structure Me where
  slot : Nat
  index : Nat
  signs : Bool
  deriving DecidableEq, Repr

inductive Choice where
  | observer
  | key (slot member : Nat)
  | conflict
  deriving DecidableEq, Repr
"""


def key_lean(x):
    if isinstance(x,str):
        return {"core.keys":"keys","core.height":"height","core.awaiting":"awaiting",
                "core.me":"me","core.halted":"halted","core.cfg":"config",
                "meValue":"m", "core.instance":"instance","none":"none"}.get(x,x)
    op,*args=x
    if op == "attr":
        owner,name=args
        if (owner,name) == ("core.cfg","committee"):
            return "committee"
        field={"abstain_below":"abstain","signer":"configured"}.get(name,name)
        return f"({key_lean(owner)}).{field}"
    if op == "me":
        return "(Me.mk "+" ".join(key_lean(a) for a in args)+")"
    if op == "tuple":
        return "("+", ".join(key_lean(a) for a in args)+")"
    if op == "some":
        return f"(some {key_lean(args[0])})"
    if op == "field":
        require(args[1] in (0,1),x)
        return f"({key_lean(args[0])}).{args[1]+1}"
    if op == "Not":
        return "(!"+key_lean(args[0])+")"
    if op in ("Eq","Lt","Le","Gt","Ge","Ne"):
        operators={"Eq":"==","Lt":"<","Le":"≤","Ge":"≥","Gt":">","Ne":"!="}
        return f"({key_lean(args[0])} {operators[op]} {key_lean(args[1])})"
    if op == "idx":
        return f"({key_lean(args[0])}.idxOf? {key_lean(args[1])})"
    if op == "get":
        return f"({key_lean(args[0])}[{key_lean(args[1])}]?)"
    if op == "lean":
        return args[0]
    raise Unsupported(f"unrenderable key expression {x}")


def clos_call(lib, cl, arg, capture=None, decide=impossible):
    require(isinstance(cl,tuple) and cl[0]=="closure", cl)
    return application(lib,cl[1],[term("closureEnv", *(cl[2:] if capture is None else capture)),arg],decide,key_call)


def key_call(st,n,a):
    lib = st.lib
    n = closure_name(lib,n)
    if n == "std::option::Option::<Arc<dyn Signer>>::is_some":
        require(a == [term("attr","k","signer")], a)
        return a[0]  # key.configured is defined as presence of the signer
    if n == "Committee::index_of":
        args_are(a,"committee","pk")
        return term("idx",*a)
    if n == "std::option::Option::<u32>::map::<(usize, u32), select_keys::{closure#3}::{closure#0}>":
        args_are(a[0:1],term("idx","committee","pk"))
        v=clos_call(lib,a[1],"i")
        return term("lean",f"((committee.idxOf? pk).map (fun i => {key_lean(v)}))")
    if n in ("<std::vec::Vec<machine::LocalKey> as Deref>::deref",
             "<std::vec::Vec<(usize, (&types::PublicKey, u64, bool))> as Deref>::deref",
             "<std::vec::Vec<(&types::PublicKey, u64, bool)> as Deref>::deref",
             "core::slice::<impl [machine::LocalKey]>::iter",
             "core::slice::<impl [(usize, (&types::PublicKey, u64, bool))]>::iter",
             "<types::PublicKey as Clone>::clone","<std::option::Option<Qc> as Clone>::clone",
             "<std::option::Option<SafetyRecord> as Clone>::clone","std::option::Option::<SafetyRecord>::as_ref",
             "<std::vec::Vec<machine::LocalKey> as DerefMut>::deref_mut"):
        require(len(a)==1, n)
        return a[0]
    if n == "<std::slice::Iter<'_, machine::LocalKey> as Iterator>::enumerate":
        args_are(a,"core.keys")
        return "keys.zipIdx"
    if n == "<Enumerate<std::slice::Iter<'_, machine::LocalKey>> as Iterator>::filter::<select_keys::{closure#0}>":
        args_are(a[:1],"keys.zipIdx")
        r=clos_call(lib,a[1],term("tuple","slot","k"))
        text=key_lean(r)
        return term("lean",f"(keys.zipIdx.filter (fun (k, slot) => {text}))")
    if n.startswith("<Filter<Enumerate<") and n.endswith(" as Iterator>::map::<(usize, (&types::PublicKey, u64, bool)), select_keys::{closure#1}>"):
        require(n == "<Filter<Enumerate<std::slice::Iter<'_, machine::LocalKey>>, select_keys::{closure#0}> as Iterator>::map::<(usize, (&types::PublicKey, u64, bool)), select_keys::{closure#1}>", n)
        r=clos_call(lib,a[1],term("tuple","slot","k"))
        return term("lean",f"({key_lean(a[0])}.map (fun (k, slot) => {key_lean(r)}))")
    if n in ("<std::iter::Map<Filter<Enumerate<std::slice::Iter<'_, machine::LocalKey>>, select_keys::{closure#0}>, select_keys::{closure#1}> as Iterator>::collect::<std::vec::Vec<(usize, (&types::PublicKey, u64, bool))>>",
             "<std::iter::Map<std::slice::Iter<'_, (usize, (&types::PublicKey, u64, bool))>, select_keys::{closure#2}> as Iterator>::collect::<std::vec::Vec<(&types::PublicKey, u64, bool)>>",
             "<FilterMap<std::slice::Iter<'_, machine::LocalKey>, take_restore::{closure#1}> as Iterator>::collect::<std::vec::Vec<SafetyRecord>>"):
        require(len(a)==1,n)
        return a[0]
    if n == "<std::slice::Iter<'_, (usize, (&types::PublicKey, u64, bool))> as Iterator>::map::<(&types::PublicKey, u64, bool), select_keys::{closure#2}>":
        v=clos_call(lib,a[1],term("tuple","slot","triple"))
        return term("lean",f"({key_lean(a[0])}.map (fun (slot, triple) => {key_lean(v)}))")
    if n == "select_signer":
        args_are(a[1:],term("attr","core.cfg","committee"),"core.height")
        st.choice = f"(choose {key_lean(a[0])} committee height)"
        return "choice"
    if n == "<std::slice::Iter<'_, (usize, (&types::PublicKey, u64, bool))> as Iterator>::find_map::<(usize, u32), select_keys::{closure#3}>":
        cl=a[1]
        require(cl[2:] == (term("attr","core.cfg","committee"),), cl)
        v=clos_call(lib,cl,term("tuple","slot",term("tuple","pk","abstain","anchored")),["committee"])
        return term("lean",f"({key_lean(a[0])}.findSome? (fun (slot, pk, abstain, anchored) => {key_lean(v)}))")
    if n == "std::option::Option::<(usize, u32)>::map::<Me, select_keys::{closure#5}>":
        v=clos_call(lib,a[1],term("tuple","s","i"))
        return term("lean",f"({key_lean(a[0])}.map (fun (s, i) => {key_lean(v)}))")
    if n in ("core::slice::<impl [machine::LocalKey]>::get::<usize>",
             "core::slice::<impl [(usize, (&types::PublicKey, u64, bool))]>::get::<usize>"):
        require(len(a)==2,n)
        return term("get",*a)
    if n == "std::option::Option::<&(usize, (&types::PublicKey, u64, bool))>::map_or::<usize, select_keys::{closure#4}>":
        v=clos_call(lib,a[2],term("tuple","s","rest"))
        return term("lean",f"(({key_lean(a[0])}.map (fun (s, rest) => {key_lean(v)})).getD {key_lean(a[1])})")
    if n == "Core::local_fault":
        args_are(a,"self",term("conflict","core.height"))
        st.effects.append(("call","conflict"))
        return "unit"
    if n == "std::option::Option::<Me>::filter::<select_keys::{closure#6}>":
        v=clos_call(lib,a[1],"meValue")
        return term("lean",f"({key_lean(a[0])}.filter (fun m => {key_lean(v)}))")
    if n == "std::option::Option::<Me>::and_then::<&machine::LocalKey, select_keys::{closure#7}>":
        v=clos_call(lib,a[1],"meValue")
        return term("lean",f"({key_lean(a[0])}.bind (fun m => {key_lean(v)}))")
    if n == "std::option::Option::<&machine::LocalKey>::map::<types::PublicKey, select_keys::{closure#8}>":
        v=clos_call(lib,a[1],"k")
        return term("lean",f"({key_lean(a[0])}.map (fun k => {key_lean(v)}))")
    if n == "SafetyRecord::fresh":
        args_are(a, "core.instance", term("attr","epoch","id"),"pk","core.height",term("attr","core.tip","commit_qc"))
        return "pk"  # public-key projection of the fresh record
    if n == "std::option::Option::<types::PublicKey>::map::<SafetyRecord, select_keys::{closure#9}>":
        require(a[1][2:] == ("core.instance",), a)
        # The printer displays only the first of four same-named disjoint captures.
        # Check the live capture operands in the caller; keep only the key projection.
        captures=["core.instance",term("attr","core.tip","commit_qc"),"core.height",term("attr","epoch","id")]
        require(all(v in st.reg.values() for v in captures), captures)
        v=clos_call(lib,a[1],"pk",captures)
        return term("lean",f"({key_lean(a[0])}.map (fun pk => {key_lean(v)}))")
    if n == "std::option::Option::<Me>::filter::<signer::{closure#0}>":
        args_are(a[:1],"core.me")
        guards = {term("attr","meValue","signs"):"m.signs"}
        ret = []
        for b in (True,False):
            def d(v):
                require(v in guards,v)
                return b
            v=clos_call(lib,a[1],"meValue",decide=d)
            ret.append(key_lean(v))
        return term("lean",f"(me.filter (fun m => {lean_if('m.signs',*ret)}))")
    raise Unsupported(f"uninterpreted key call {n} {a}")


def key_select(lib):
    # Rust's sum tags are implicit, so recover declaration order and reject
    # explicit discriminants, conditional variants and added fields.
    source=mask_rust_comments(rust_item("crates/iroha_sumeragi/src/safety.rs::pub enum SignerChoice {")[2])
    variants=re.findall(r"^    (\w+)(?:,| \{)",source,re.M)
    require(set(variants)=={"Observer","Conflict","Key"} and len(variants)==3 and "#" not in source and "=" not in source,variants)
    rows, choices=[],set()
    for tag in variants:
        def decide(v):
            require(v==term("discriminant","choice"),v)
            return variants.index(tag)
        st=Trace(lib,"select_keys",["self"],decide,key_call)
        def variant(t,o,i):
            require(tag=="Key" and t=="Key" and o=="choice" and i in (0,1),(tag,t,o,i))
            return ["slot","member"][i]
        st.variant=variant
        st.run()
        choices.add(st.choice)
        require([x[1] for x in st.effects] in (["core.me","core.safety"],["core.me","core.safety","conflict"]), st.effects)
        me=key_lean(st.writes["core.me"])
        safety=key_lean(st.writes["core.safety"])
        # Share the evaluated Option Me between the state update and the fresh-record path.
        if me!="none" and me in safety:
            safety=safety.replace(me,"selected")
        case={"Key":".key slot member","Conflict":".conflict","Observer":".observer"}[tag]
        fault=str(st.effects[-1]==("call","conflict")).lower()
        rows.append(f"  | {case} =>\n    let selected : Option Me := {me}\n    (selected, {safety}, {fault})")
    require(len(choices)==1,choices)
    return ("def selectKeys (choose : List (Nat × UInt64 × Bool) → List Nat → UInt64 → Choice)\n"
            "    (keys : List Key) (committee : List Nat) (height : UInt64) : Option Me × Option Nat × Bool :=\n"
            "  match "+choices.pop()+" with\n"+"\n".join(rows)+"\n")


def restore_call(st, n, a):
    n=closure_name(st.lib,n)
    if n=="<&mut std::vec::Vec<machine::LocalKey> as IntoIterator>::into_iter":
        args_are(a,"core.keys")
        return "keyIter"
    if n=="<&std::vec::Vec<SafetyRecord> as IntoIterator>::into_iter":
        args_are(a,"due")
        return "dueIter"
    if n in ("<std::slice::IterMut<'_, machine::LocalKey> as Iterator>::next",
             "<std::slice::Iter<'_, SafetyRecord> as Iterator>::next"):
        it="due" if "SafetyRecord" in n else "keys"
        args_are(a,"dueIter" if it=="due" else "keyIter")
        st.loops[st.pc]=it+"Back"
        st.checks.append(it)
        return it+"Next"
    if n == "std::option::Option::<&SafetyRecord>::is_some_and::<take_restore::{closure#0}>":
        args_are(a[:1],term("attr","k","restore"))
        v=clos_call(st.lib,a[1],"record")
        st.old=f"(k.restore.any (fun record => {key_lean(v)}))"
        return "old"
    if n == "<std::slice::Iter<'_, machine::LocalKey> as Iterator>::filter_map::<SafetyRecord, take_restore::{closure#1}>":
        args_are(a[:1],"core.keys")
        cl=a[1]
        def nested(t,n2,actual):
            name=closure_name(t.lib,n2)
            if name == "std::option::Option::<SafetyRecord>::filter::<take_restore::{closure#1}::{closure#0}>":
                pred=clos_call(t.lib,actual[1],"record")
                return term("lean",f"({key_lean(actual[0])}.filter (fun record => {key_lean(pred)}))")
            return key_call(t,n2,actual)
        v=application(st.lib,cl[1],[term("closureEnv",*cl[2:]),"k"],impossible,nested)
        st.due=f"(pruned.filterMap (fun k => {key_lean(v)}))"
        return "due"
    if n == "restart::<impl Core>::record_matches_tip":
        args_are(a,"self","record")
        return "matches"
    if n == "Core::halt":
        args_are(a,"self","inconsistent")
        st.effects.append(("call","halt"))
        return "unit"
    if n == "Core::signer":
        args_are(a,"self")
        return "selectedSigner"
    if n in ("<std::option::Option<Me> as Try>::branch","<std::option::Option<&mut machine::LocalKey> as Try>::branch"):
        require(len(a)==1 and a[0] in ("selectedSigner","slotLookup"),a)
        return term("try",a[0])
    if n == "<std::option::Option<SafetyRecord> as FromResidual<std::option::Option<Infallible>>>::from_residual":
        args_are(a,"none")
        return "none"
    if n == "core::slice::<impl [machine::LocalKey]>::get_mut::<usize>":
        args_are(a,"core.keys",term("attr","meValue","slot"))
        return "slotLookup"
    if n=="std::option::Option::<SafetyRecord>::take_if::<take_restore::{closure#2}>":
        args_are(a[:1],term("attr","k","restore"))
        pred=clos_call(st.lib,a[1],"record")
        st.pick=key_lean(pred)
        st.effects.append(("call","take"))
        return "taken"
    return key_call(st,n,a)


def restore_functions(lib):
    sign=application(lib,"signer",["self"],impossible,key_call)
    conditions={"keysNext":"key", "dueNext":"due", term("try","selectedSigner"):"signer",
                term("try","slotLookup"):"slot"}
    emitted, old, due, picks = {}, set(), set(), set()
    for key, stale, exists, matches, signer, slot in values(range(6)):
        def decision(x):
            if x in ("old","matches"):
                return {"old":stale,"matches":matches}[x]
            require(isinstance(x,tuple) and x[0]=="discriminant" and x[1] in conditions,x)
            return {"key":key,"due":exists,"signer":not signer,"slot":not slot}[conditions[x[1]]]
        st=Trace(lib,"take_restore",["self"],decision,restore_call)
        def variant(tag,o,i):
            require(i==0,(tag,o,i))
            if tag=="Some" and o=="keysNext" and key: return "k"
            if tag=="Some" and o=="dueNext" and exists: return "record"
            if tag=="Continue" and o==term("try","selectedSigner") and signer: return "meValue"
            if tag=="Continue" and o==term("try","slotLookup") and slot: return "k"
            raise Unsupported(f"invalid restore unwrap {tag} {o}")
        st.variant=variant
        st.loops,st.checks={},[]
        val=st.run()
        if key:
            require(st.checks==["keys"] and val=="keysBack", (st.checks,val))
            if st.effects:
                require(st.effects==[("write",term("attr","k","restore"),"none")],st.effects)
                branch="{ k with restore := none }"
            else:
                branch="k"
            old.add(st.old)
            emitted["key",stale]=branch
        elif exists:
            require(st.checks==["keys","due"],st.checks)
            if val=="dueBack":
                require(not st.effects,st.effects)
                branch="true"
            else:
                require(val=="none" and st.effects==[("call","halt")], (val,st.effects))
                branch="false"
            emitted["due",matches]=branch
            due.add(st.due)
        else:
            require(st.checks==["keys","due"],st.checks)
            if val=="taken":
                require(st.effects==[("call","take")] and signer and slot,st.effects)
                picks.add(st.pick)
                branch="taken"
            else:
                require(val=="none" and not st.effects,(val,st.effects))
                branch="(pruned, false, none)"
            emitted["finish",signer,slot]=branch
    require(len(old)==len(picks)==len(due)==1,"restore operand inconsistency")
    for s,k in values(range(2)):
        require(emitted["finish",s,k]==("taken" if s and k else "(pruned, false, none)"),emitted)
    prune=lean_if(old.pop(),emitted["key",True],emitted["key",False])
    checks=lean_if("matchesTip record",emitted["due",True],emitted["due",False])
    return f"""def pruneKeys (keys : List Key) (height : UInt64) : List Key :=
  keys.map (fun k => {prune})

def dueRecords (pruned : List Key) (height : UInt64) : List Record :=
  {due.pop()}

def takeRestore (keys : List Key) (me : Option Me) (awaiting : Bool) (height : UInt64)
    (matchesTip : Record → Bool) : List Key × Bool × Option Record :=
  let pruned := pruneKeys keys height
  let due := dueRecords pruned height
  if due.all (fun record => {checks}) then
    match {key_lean(sign)} with
    | none => (pruned, false, none)
    | some m =>
      match pruned[m.slot]? with
      | none => (pruned, false, none)
      | some k =>
        match k.restore.filter (fun record => {picks.pop()}) with
        | none => (pruned, false, none)
        | some r => (pruned.set m.slot {{ k with restore := none }}, false, some r)
  else (pruned, true, none)
"""


def key_functions(lib):
    return KEY_TYPES + "\n" + key_select(lib) + "\n" + restore_functions(lib)


@dataclass(frozen=True)
class _SignerValue:
    ty: str
    data: object


_SIGNER_KEY = "(&types::PublicKey, u64, bool)"
_SIGNER_SAVED = "(usize, u32, u64, bool)"
_SIGNER_ITEM = "(usize, &" + _SIGNER_KEY + ")"


def _signer_tuple(*values):
    return _SignerValue("(" + ", ".join(v.ty for v in values) + ")", values)


def _signer_option(ty, value):
    if value is not None and value.ty != ty:
        raise Unsupported("select_signer option payload mismatch")
    return _SignerValue("Option<" + ty + ">", value)


def _signer_ref(value):
    return _SignerValue("&" + value.ty, value)


def _signer_lean(value):
    if value.ty.startswith("Option<"):
        return "none" if value.data is None else f"(some {_signer_lean(value.data)})"
    if isinstance(value.data, tuple):
        return "(" + ", ".join(map(_signer_lean, value.data)) + ")"
    if isinstance(value.data, str):
        return value.data
    raise Unsupported("select_signer cannot export " + value.ty)


class _SignerStep:
    """Run to return or the next backedge, preserving all loop-carried operands."""

    def __init__(self, flow, seen, has_row, has_member, saved):
        self.flow, self.seen = flow, seen
        self.has_row, self.has_member = has_row, has_member
        saved_tuple = _signer_tuple(*[_SignerValue(t, v) for t, v in
            zip(("usize", "u32", "u64", "bool"), ("svSlot", "svMember", "svBelow", "svAnchored"))])
        self.saved = _signer_option(_SIGNER_SAVED, saved_tuple if saved else None)
        self.initial_found = None
        self.loop = None

    @staticmethod
    def read(raw, env):
        """Resolve reborrows, checked numeric field projections, and Some downcasts."""
        raw = re.sub(r"^(?:no_retag )?(?:copy|move) ", "", raw)
        if raw in env:
            return env[raw]
        read = lambda x: _SignerStep.read(x, env)
        if raw.startswith("&mut ") or raw.startswith("&"):
            return _signer_ref(read(raw.removeprefix("&mut ").removeprefix("&")))
        if m := re.fullmatch(r"\(\*(_\d+)\)", raw):
            ref = read(m[1])
            if ref.ty.startswith("&"):
                return ref.data
        if m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", raw):
            obj = read(m[1])
            i = int(m[2])
            if isinstance(obj.data, tuple) and i < len(obj.data):
                field = obj.data[i]
                if field.ty == m[3]:
                    return field
        if m := re.fullmatch(r"\((_\d+) as Some\)", raw):
            opt = read(m[1])
            if opt.ty.startswith("Option<") and opt.data is not None:
                return _SignerValue("Some", (opt.data,))
        if m := re.fullmatch(r"discriminant\((_\d+)\)", raw):
            opt = read(m[1])
            if opt.ty.startswith("Option<"):
                return _SignerValue("tag", int(opt.data is not None))
        if raw == "std::option::Option::<(usize, u32, u64, bool)>::None":
            return _signer_option(_SIGNER_SAVED, None)
        if m := re.fullmatch(r"std::option::Option::<\(usize, u32, u64, bool\)>::Some\((.+)\)", raw):
            return _signer_option(_SIGNER_SAVED, read(m[1]))
        if m := re.fullmatch(r"\(((?:copy|move) _\d+(?:, (?:copy|move) _\d+)+)\)", raw):
            return _signer_tuple(*(read(s) for s in m[1].split(", ")))
        if m := re.fullmatch(r"(Ge|Gt|Lt|Le|Eq|Ne)\(([^,]+), (.+)\)", raw):
            a, b = read(m[2]), read(m[3])
            if a.ty == b.ty == "u64":
                op = {"Ge":"≥", "Gt":">", "Lt":"<", "Le":"≤", "Eq":"=", "Ne":"≠"}[m[1]]
                return _SignerValue("guard", f"{_signer_lean(a)} {op} {_signer_lean(b)}")
        if raw in ("SignerChoice::Conflict", "SignerChoice::Observer"):
            return _SignerValue("choice", "." + raw.split("::")[-1].lower())
        if m := re.fullmatch(r"SignerChoice::Key \{ slot: (.+), member: (.+) \}", raw):
            slot, member = read(m[1]), read(m[2])
            if slot.ty == "usize" and member.ty == "u32":
                return _SignerValue("choice", f".key {slot.data} {member.data}")
        raise Unsupported("uninterpreted select_signer rvalue: " + raw)

    def call(self, name, args):
        calls = {
            "core::slice::<impl [(&types::PublicKey, u64, bool)]>::iter": ("keys", "iter"),
            "<std::slice::Iter<'_, (&types::PublicKey, u64, bool)> as Iterator>::enumerate": ("iter", "enum"),
            "<Enumerate<std::slice::Iter<'_, (&types::PublicKey, u64, bool)>> as IntoIterator>::into_iter": ("enum", "enumerated keys"),
        }
        if name in calls:
            before, after = calls[name]
            if args == [_SignerValue(before, before)]:
                return _SignerValue(after, after)
        elif name == "Committee::index_of":
            if args == [_SignerValue("committee", "committee"), _signer_ref(_SignerValue("types::PublicKey", "pk"))]:
                member = _SignerValue("u32", "member") if self.has_member else None
                return _signer_option("u32", member)
        elif name == "std::option::Option::<(usize, u32, u64, bool)>::is_some":
            if len(args) == 1 and args[0].ty == "&Option<" + _SIGNER_SAVED + ">":
                return _SignerValue("knownBool", args[0].data.data is not None)
        raise Unsupported("uninterpreted select_signer call or operands: " + name)

    def walk(self, pc, env, prior, loop_locals):
        if pc in prior or pc not in self.flow:
            raise Unsupported("unexpected select_signer cycle or target " + pc)
        self.seen.add(pc)
        code = self.flow[pc]
        prior = prior | {pc}
        for index, line in enumerate(code):
            last = index == len(code) - 1
            read = lambda raw: self.read(raw, env)
            def go(dest):
                if not last:
                    raise Unsupported("early select_signer terminator")
                if dest == self.loop and loop_locals is not None:
                    if not self.has_row:
                        raise Unsupported("select_signer iterates past the end")
                    return "signerLoop committee height tail (slot + 1) " + _signer_lean(env[self.initial_found])
                return self.walk(dest, env.copy(), prior, loop_locals)
            if m := re.fullmatch(r"goto -> (bb\d+);", line):
                return go(m[1])
            if line == "return;" and last and env.get("_0", _SignerValue("", "")).ty == "choice":
                return env["_0"].data
            if m := re.fullmatch(r"switchInt\((.*)\) -> \[(.*)\];", line):
                cond = read(m[1])
                pairs = [re.fullmatch(r"(0|1|otherwise): (bb\d+)", part) for part in m[2].split(", ")]
                if None in pairs or len({p[1] for p in pairs}) != len(pairs):
                    raise Unsupported("invalid select_signer switch table")
                dest = {p[1]: p[2] for p in pairs}
                if cond.ty == "tag" and set(dest) == {"0","1","otherwise"}:
                    if self.flow.get(dest["otherwise"]) != ["unreachable;"]:
                        raise Unsupported("select_signer invalid-tag block")
                    self.seen.add(dest["otherwise"])
                    return go(dest[str(cond.data)])
                if cond.ty in ("bool", "guard", "knownBool") and set(dest) == {"0","otherwise"}:
                    if cond.ty == "knownBool":
                        return go(dest["otherwise" if cond.data else "0"])
                    return f"(if {cond.data} then {go(dest['otherwise'])} else {go(dest['0'])})"
                raise Unsupported("ill-typed select_signer switch")
            if not (m := re.fullmatch(r"(_\d+) = (.+);", line)):
                raise Unsupported("uninterpreted select_signer instruction " + line)
            target, expr = m.groups()
            if target in ("_1","_2","_3") or (loop_locals is not None and target in loop_locals
                                               and target != self.initial_found):
                raise Unsupported("select_signer changes a loop invariant")
            if c := re.fullmatch(r"(.+)\(([^()]*)\) -> \[return: (bb\d+), unwind continue\]", expr):
                name, operands, dest = c.groups()
                args = [read(arg) for arg in operands.split(", ")]
                if name == "<Enumerate<std::slice::Iter<'_, (&types::PublicKey, u64, bool)>> as Iterator>::next":
                    if args != [_signer_ref(_SignerValue("enumerated keys", "enumerated keys"))]:
                        raise Unsupported("select_signer advances an unrelated iterator")
                    if self.loop is not None or self.initial_found is None:
                        raise Unsupported("extra select_signer iterator or missing initial state")
                    self.loop = pc
                    # Locals in the loop header are recreated each iteration. Only the
                    # input, iterator and found value survive a backedge.
                    loop_locals = set(env) - {line.split(" = ")[0] for line in code}
                    env[self.initial_found] = self.saved
                    row = _signer_tuple(_signer_ref(_SignerValue("types::PublicKey", "pk")),
                                        _SignerValue("u64", "below"), _SignerValue("bool", "anchored"))
                    pair = _signer_tuple(_SignerValue("usize", "slot"), _signer_ref(row))
                    env[target] = _signer_option(_SIGNER_ITEM, pair if self.has_row else None)
                else:
                    env[target] = self.call(name, args)
                return go(dest)
            if last:
                raise Unsupported("unterminated select_signer block " + pc)
            value = read(expr)
            if loop_locals is None and value == _signer_option(_SIGNER_SAVED, None):
                if self.initial_found is not None:
                    raise Unsupported("ambiguous select_signer accumulator")
                self.initial_found = target
            env[target] = value
        raise Unsupported("unfinished select_signer block")


def signer_program(mir):
    """Derive both empty-input and nonempty-input clauses of the recursive scan."""
    header = "fn select_signer(_1: &[(&types::PublicKey, u64, bool)], _2: &Committee, _3: u64) -> SignerChoice {"
    if mir.count("\n" + header + "\n") != 1:
        raise Unsupported("unexpected select_signer signature")
    start = mir.index("\n" + header + "\n") + 1
    end = mir.find("\n}", start)
    if end == -1 or " (cleanup): {" in mir[start:end]:
        raise Unsupported("unexpected select_signer body or cleanup edge")
    flow = blocks(mir[start:end+2])
    seen = set()
    def run(row, member, saved):
        step = _SignerStep(flow, seen, row, member, saved)
        env = {"_1": _SignerValue("keys","keys"), "_2": _SignerValue("committee","committee"),
               "_3": _SignerValue("u64","height")}
        return step.walk("bb0", env, set(), None)
    code = ["/-- Enumerated configured keys and the one candidate carried over a backedge. -/",
            "def signerLoop (committee : List Nat) (height : UInt64) :",
            "    List (Nat × UInt64 × Bool) → Nat → Option (Nat × Nat × UInt64 × Bool) → Choice",
            "  | [], _, none => " + run(False, False, False),
            "  | [], _, some (svSlot, svMember, svBelow, svAnchored) => " + run(False, False, True)]
    for saved, pattern in [(False, "none"), (True, "some (svSlot, svMember, svBelow, svAnchored)")]:
        code += ["  | (pk, below, anchored) :: tail, slot, " + pattern + " =>",
                 "    match committee.idxOf? pk with",
                 "    | none => " + run(True, False, saved),
                 "    | some member => " + run(True, True, saved)]
    if set(flow) != seen:
        raise Unsupported("uninterpreted select_signer blocks " + str(sorted(set(flow) - seen)))
    code += ["", "/-- select_signer with canonical committee index lookup. -/",
             "def choose (keys : List (Nat × UInt64 × Bool)) (committee : List Nat) (height : UInt64) : Choice :=",
             "  signerLoop committee height keys 0 none"]
    return "\n".join(code) + "\n"


def resume_view_program(mir):
    record_fields = {"proposal": "RecordedProposal", "prepare": "RecordedVote",
                     "timeout": "RecordedTimeout", "lock": "Qc", "high_tc": "TimeoutCert"}
    names = {key: ("highTc" if key == "high_tc" else key) for key in record_fields}
    layouts = {t: fields(mir, t) for t in ("SafetyRecord", *record_fields.values())}
    path = "crates/iroha_sumeragi/src/safety.rs"
    signatures = {"timeout_view": "std::option::Option<u64>", "resume_view": "u64"}
    output = []
    for root, result_type in signatures.items():
        body = method(mir, path, root, "(_1: &SafetyRecord) -> " + result_type)
        if " (cleanup): {" in body:
            raise Unsupported("unexpected record-view cleanup")
        closures = {}
        owner = body.split("(_1:", 1)[0]
        for head in re.finditer(re.escape(owner) + r"::\{closure#\d+\}\(_1: (\{closure@[^}]+\}), _2: &?(\w+)\) -> u64 \{$", mir, re.M):
            end = mir.index("\n}", head.end())
            if head[1] in closures:
                raise Unsupported("duplicate view closure")
            closures[head[1]] = (head[2], mir[head.start():end+2])
        closure_calls = set()

        def lower(item, env):
            if " (cleanup): {" in item:
                raise Unsupported("unexpected view closure cleanup")
            cfg = blocks(item)
            visited = set()
            pc = "bb0"
            def read(operand):
                operand = re.sub(r"^(?:move |copy |&)", "", operand)
                if operand in env:
                    return env[operand]
                if m := re.fullmatch(r"const (\d+)_u64", operand):
                    return "u64", m[1]
                if m := re.fullmatch(r"\((?:\(\*(_\d+)\)|(_\d+))\.(\d+): ([\w:<>]+)\)", operand):
                    ty, _ = read(m[1] or m[2])
                    i = int(m[3])
                    if ty == "SafetyRecord":
                        for name, payload_ty in record_fields.items():
                            if layouts[ty][name] == i and m[4] == "std::option::Option<" + (
                                ("message::" if payload_ty in ("Qc", "TimeoutCert") else "safety::") + payload_ty + ">"):
                                return "Option<" + payload_ty + ">", names[name]
                    if ty in record_fields.values() and layouts[ty]["view"] == i and m[4] == "u64":
                        return "u64", "v"
                if operand.startswith("[") and operand.endswith("]"):
                    xs = [read(arg) for arg in operand[1:-1].split(", ")]
                    if all(ty == "Option<u64>" for ty, _ in xs):
                        return "array", [value for _, value in xs]
                raise Unsupported("unexpected record-view operand " + operand)

            def call(name, args):
                if m := re.fullmatch(r"std::option::Option::<(\w+)>::as_ref", name):
                    if len(args) == 1:
                        ty, x = read(args[0])
                        if ty == "Option<" + m[1] + ">":
                            return "Option<&" + m[1] + ">", x
                if m := re.fullmatch(r"std::option::Option::<(&?\w+)>::map::<u64, (\{closure@[^}]+\})>", name):
                    if len(args) == 2 and args[1] == "const ZeroSized: " + m[2] and m[2] in closures:
                        ty, x = read(args[0])
                        ct, code = closures[m[2]]
                        if ct == m[1].lstrip("&") and ty == "Option<" + m[1] + ">":
                            closure_calls.add(m[2])
                            value_ty, expr = lower(code, {"_2": (ct, "v")})
                            if value_ty != "u64":
                                raise Unsupported("wrong view closure result")
                            return "Option<u64>", x if expr == "v" else f"({x}.map fun v => {expr})"
                if name == "core::num::<impl u64>::saturating_add" and len(args) == 2:
                    (tx, x), (ty, y) = map(read, args)
                    if tx == ty == "u64":
                        return "u64", f"(Sumeragi.TipWindow.sat {x} (({y} : UInt64).toNat))"
                if m := re.fullmatch(r"<\[std::option::Option<u64>; (\d+)\] as IntoIterator>::into_iter", name):
                    if len(args) == 1:
                        ty, xs = read(args[0])
                        if ty == "array" and len(xs) == int(m[1]):
                            return "iter", xs
                if m := re.fullmatch(r"<std::array::IntoIter<std::option::Option<u64>, (\d+)> as Iterator>::flatten", name):
                    if len(args) == 1:
                        ty, xs = read(args[0])
                        if ty == "iter" and len(xs) == int(m[1]):
                            return "flattened", xs
                if m := re.fullmatch(r"<std::iter::Flatten<std::array::IntoIter<std::option::Option<u64>, (\d+)>> as Iterator>::(max|min)", name):
                    if len(args) == 1:
                        ty, xs = read(args[0])
                        if ty == "flattened" and len(xs) == int(m[1]):
                            fields_expr = "[" + ", ".join(xs) + "]"
                            return "Option<u64>", f"(({fields_expr} : List (Option UInt64)).filterMap id).{m[2]}?"
                if name == "std::option::Option::<u64>::unwrap_or" and len(args) == 2:
                    (tx, x), (ty, y) = map(read, args)
                    if tx == "Option<u64>" and ty == "u64":
                        return "u64", f"({x}).getD {y}"
                raise Unsupported("unexpected record-view call or operands " + name)

            while pc in cfg and pc not in visited:
                visited.add(pc)
                code = cfg[pc]
                for i, line in enumerate(code):
                    if line == "return;" and i == len(code)-1 and set(cfg) == visited and "_0" in env:
                        return env["_0"]
                    assignment = re.fullmatch(r"(_\d+) = (.+);", line)
                    if not assignment:
                        raise Unsupported("unexpected record-view statement " + line)
                    dst, expr = assignment.groups()
                    c = re.fullmatch(r"(.+)\((.*)\) -> \[return: (bb\d+), unwind continue\]", expr)
                    if c and i == len(code) - 1:
                        env[dst] = call(c[1], c[2].split(", "))
                        pc = c[3]
                        break
                    if i == len(code) - 1:
                        raise Unsupported("missing record-view terminator")
                    env[dst] = read(expr)
                else:
                    raise Unsupported("unfinished record-view block")
            raise Unsupported("unknown record-view block or cycle")

        ty, expr = lower(body, {"_1": ("SafetyRecord", "record")})
        if set(closures) != closure_calls or ty != result_type.replace("std::option::", ""):
            raise Unsupported("unaccounted record-view closure or invalid return")
        if root == "timeout_view":
            if expr != "timeout":
                raise Unsupported("timeout-view helper now depends on other fields")
            output.append("def timeoutView (timeout : Option UInt64) : Option UInt64 := " + expr)
        else:
            output.append("def resumeView (proposal prepare timeout lock highTc : Option UInt64) : UInt64 :=\n  " + expr)
    return "\n\n".join(output) + "\n"


# Normal-return effects of the height-entry leaf calls. Symbolic execution keeps
# the operands of calls, the ordering of writes, and both edges of each test.
def _leaf_programs(mir):
    import re
    from sumeragi_reducer_mir import Unsupported, blocks, fields, method

    machine = "crates/iroha_sumeragi/src/machine/"
    layouts = {k: {i: s for s, i in fields(mir, k).items()}
               for k in ("Core", "LocalParams", "HeightConfig", "ChainParams", "TimeoutCert", "Qc")}
    paths = {"core": "Core", "core.local": "LocalParams", "core.cfg": "HeightConfig",
             "core.cfg.params": "ChainParams", "tc": "TimeoutCert", "lock": "Qc"}
    def need(ok, message):
        if not ok:
            raise Unsupported(f"entry leaf: {message}")

    def atom(value):
        return f"({value})" if " " in value else value

    def run(file, name, sig, arguments, output, closure_sites=()):
        item = method(mir, machine + file + ".rs", name, sig)
        graph = blocks(item)
        # Unwinding has no normal successor. Follow the actual cleanup edges.
        # For these leaves the only live destructor on unwind is a TimeoutCert.
        clean = dict(re.findall(r"^    (bb\d+) \(cleanup\): \{\n(.*?)^    \}", item, re.M | re.S))
        edges = set(re.findall(r"unwind: (bb\d+)", "\n".join(row for rows in graph.values() for row in rows)))
        visited_cleanup = set()
        while edges:
            node = edges.pop()
            if node in visited_cleanup:
                continue
            need(node in clean, f"{name} cleanup edge {node}")
            visited_cleanup.add(node)
            term = clean[node].strip()
            if term == "resume;":
                continue
            drop = re.fullmatch(r"drop\((_\d+)\) -> \[return: (bb\d+), unwind terminate\(cleanup\)\];", term)
            if drop:
                need(re.search(r"let (?:mut )?" + drop[1] + r": (?:message::)?TimeoutCert;", item), term)
                edges.add(drop[2])
                continue
            flag = re.fullmatch(r"switchInt\(copy (_\d+)\) -> \[0: (bb\d+), otherwise: (bb\d+)\];", term)
            need(flag and re.search(r"let (?:mut )?" + flag[1] + r": bool;", item), term)
            edges.update((flag[2],flag[3]))
        need(visited_cleanup == clean.keys(), f"{name}: unreachable cleanup")

        seen = set()
        def visit(block, env, effects, parents):
            need(block in graph and block not in parents, f"{name} edge {block}")
            seen.add(block)
            env = env.copy()
            effects = list(effects)
            parents = parents | {block}
            def read(raw):
                raw = re.sub(r"^(?:move |no_retag copy |copy |&mut |&|const )", "", raw)
                if raw in env:
                    return env[raw]
                if raw.startswith("(*") and raw.endswith(")") and re.fullmatch(r"\(\*_\d+\)", raw):
                    return read(raw[2:-1])
                if raw in ("true", "false"):
                    return raw
                if m := re.fullmatch(r"(\d+)_u64", raw):
                    return m[1]
                if m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", raw):
                    base, ix, ty = m.groups()
                    if m2 := re.fullmatch(r"\((.+) as Some\)", base):
                        value = read(m2[1])
                        names = {"usableTC": "tc", "usableLock": "lock", "body?": "body"}
                        need(ix == "0" and value in names, raw)
                        return names[value]
                    owner = read(base)
                    if owner.startswith("capture:"):
                        need(ix == "0", raw)
                        return owner.removeprefix("capture:")
                    need(owner in paths and int(ix) in layouts[paths[owner]], raw)
                    return owner + "." + layouts[paths[owner]][int(ix)]
                if name == "propose" and raw == "std::option::Option::<Box<TimeoutCert>>::None":
                    return "noExclusion"
                raise Unsupported(f"{name} operand {raw}")

            def rhs(raw):
                if m := re.fullmatch(r"(Gt|Ge|Ne|Eq|Lt|Le)\((.+), (.+)\)", raw):
                    op, left, right = m.groups()
                    op = {"Gt":">","Ge":"≥","Ne":"!=","Eq":"==","Lt":"<","Le":"≤"}[op]
                    symbols = {"core.local.t_max":"limit","core.reported_t_req":"previous",
                               "core.view":"view"}
                    a, b = read(left), read(right)
                    a, b = symbols.get(a, a), symbols.get(b, b)
                    return f"{atom(a)} {op} {atom(b)}"
                if m := re.fullmatch(r"(Action::Halt|Action::LocalFault|Build::Scheduled|std::option::Option::<HaltReason>::Some|std::option::Option::<TimeoutCert>::Some|std::option::Option::<u64>::Some|Not|discriminant)\((.+)\)", raw):
                    fn, arg = m[1], read(m[2])
                    if fn == "Not":
                        return f"!{atom(arg)}"
                    if fn == "discriminant":
                        cases = {"usableTC":"(usableTC tcView view)", "usableLock":"(hasLock && usableLock)", "body?":"hasBody"}
                        need(arg in cases, raw)
                        return cases[arg]
                    names = {("Action::Halt","reason"):".pushHalt", ("Action::LocalFault","fault"):".pushFault fault",
                             ("Build::Scheduled","scheduledAt"):"scheduledValue",
                             ("std::option::Option::<HaltReason>::Some","reason"):"haltValue",
                             ("std::option::Option::<TimeoutCert>::Some","tc"):"someTC"}
                    if fn == "std::option::Option::<u64>::Some":
                        return "(some " + atom(arg) + ")"
                    need((fn,arg) in names, (fn,arg))
                    return names[fn,arg]
                if m := re.fullmatch(r"LocalFault::ConfigTooTight \{ t_req: (.+) \}", raw):
                    return "(.tooTight " + atom(read(m[1])) + ")"
                if m := re.fullmatch(r"(\{closure@[^}]+\}) \{ self: (.+) \}", raw):
                    need(m[1] == closure_sites[0] and read(m[2]) == "core.view", raw)
                    return "viewPredicate"
                if raw.startswith("const ZeroSized: "):
                    need(len(closure_sites) == 2 and raw[17:] == closure_sites[1], raw)
                    return "lockPredicate"
                return read(raw)

            def call(fn, raw_args):
                args = tuple(rhs(x) for x in raw_args.split(", ")) if raw_args else ()
                pure = {
                    ("effective_t_max", ("core.local","core.cfg")): "effective",
                    ("Pacemaker::t_max_eff", ("core.pm",)): "oldCap",
                    ("Committee::n", ("core.cfg.committee",)): "committeeSize",
                    ("t_req_nominal", ("core.local","core.cfg.params","committeeSize")): "required",
                    ("std::option::Option::<HaltReason>::is_none", ("core.halted",)): "!halted",
                    ("propose::<impl Core>::leader_eligible", ("core",)): "me?",
                    ("std::option::Option::<Me>::is_none", ("me?",)): "!eligible",
                    ("Pacemaker::propose_time", ("core.pm","core.t_enter","core.cfg.params.block_time")): "scheduledAt",
                    ("<std::option::Option<TimeoutCert> as Clone>::clone", ("core.high_tc",)): "highTC",
                    ("std::option::Option::<Qc>::as_ref", ("tc.high_pqc",)): "lock?",
                    ("BTreeMap::<Hash32, AvailableBody>::get::<Hash32>", ("core.blocks","lock.block_hash")):"body?",
                    ("std::option::Option::<&AvailableBody>::cloned", ("body?",)): "body?",
                    ("Core::signer_keys", ("core","lock")):"sources",
                }
                if (fn,args) in pure:
                    return pure[fn,args]
                if closure_sites:
                    if (fn,args)==(f"std::option::Option::<TimeoutCert>::filter::<{closure_sites[0]}>",("highTC","viewPredicate")):
                        return "usableTC"
                    if (fn,args)==(f"std::option::Option::<&Qc>::filter::<{closure_sites[1]}>",("lock?","lockPredicate")):
                        return "usableLock"
                if fn=="core::num::<impl u64>::checked_add" and len(args)==2 and args[0]=="tc.view" and args[1].isdecimal():
                    return f"AppliedNotice.ahead tcView {args[1]}"
                if fn=="<std::option::Option<u64> as PartialEq>::eq" and len(args)==2:
                    return f"{atom(args[0])} == {atom(args[1])}"
                if fn=="Core::local_fault" and len(args)==2 and args[0]=="core" and args[1].startswith("(.tooTight "):
                    effects.append(f"localFaultOps {args[1]}")
                elif fn=="std::vec::Vec::<Action>::push" and len(args)==2 and args[0]=="core.out" and args[1] in (".pushHalt",".pushFault fault"):
                    effects.append("["+args[1]+"]")
                else:
                    ops = {
                        ("Pacemaker::set_t_max_eff", ("core.pm","effective")):"[.setCap effective]",
                        ("propose::<impl Core>::request_build", ("core",)):"[.requestBuild]",
                        ("propose::<impl Core>::propose_block", ("core","body","someTC","noExclusion")):"[.proposeHeld]",
                        ("machine::sync::<impl Core>::want", ("core","lock.block_hash","core.height","sources")):"[.wantHeld]",
                    }
                    need((fn,args) in ops, (fn,args))
                    effects.append(ops[fn,args])
                return "()"

            rows = graph[block]
            for row in rows[:-1]:
                need(" = " in row and row.endswith(";"), row)
                lhs, raw = row[:-1].split(" = ",1)
                val = rhs(raw)
                if re.fullmatch(r"_\d+",lhs):
                    need(lhs not in arguments, lhs)
                    env[lhs]=val
                else:
                    place = read(lhs)
                    writes = {("core.halted","haltValue"):"[.setHalted]", ("core.reported_t_req","required"):"[.setReported required]",
                              ("core.build","scheduledValue"):"[.schedule scheduledAt]", ("core.repropose","true"):"[.repropose]"}
                    need((place,val) in writes,(place,val))
                    effects.append(writes[place,val])
            end = rows[-1]
            if end=="return;":
                return " ++ ".join(effects) if effects else ("[]" if output=="ops" else env["_0"])
            if m := re.fullmatch(r"(_\d+) = (.+?)\((.*)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];",end):
                need(m[1] not in arguments,m[1])
                env[m[1]]=call(m[2],m[3])
                return visit(m[4],env,effects,parents)
            if m := re.fullmatch(r"goto -> (bb\d+);",end):
                return visit(m[1],env,effects,parents)
            if m := re.fullmatch(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];",end):
                need(read(m[1]) in ("tc",), end)
                return visit(m[2],env,effects,parents)
            if m := re.fullmatch(r"switchInt\((.+)\) -> \[(.+)\];",end):
                test=read(m[1])
                branches = {}
                for edge in m[2].split(", "):
                    k,v=edge.split(": ")
                    need(k not in branches and v in graph, edge)
                    branches[k]=v
                need(set(branches) in ({"0","otherwise"},{"0","1","otherwise"}),end)
                if "1" in branches:
                    need(graph[branches["otherwise"]]==["unreachable;"], end)
                    seen.add(branches["otherwise"])
                # Drop flags have known values. Their untaken normal edges can
                # only be skipped when covered by another path or unreachable.
                if test in ("true","false"):
                    return visit(branches.get("1",branches["otherwise"]) if test=="true" else branches["0"],env,effects,parents)
                yes=visit(branches.get("1",branches["otherwise"]),env,effects,parents)
                no=visit(branches["0"],env,effects,parents)
                return yes if yes == no else f"(if {test} then {yes} else {no})"
            raise Unsupported(f"entry leaf terminator {end}")
        body=visit("bb0",arguments,[],set())
        need(seen==graph.keys(),f"{name}: unaccounted blocks {graph.keys()-seen}")
        return body

    p = "propose"
    sig = "(_1: &mut Core) -> ()"
    source = method(mir,machine+p+".rs",p,sig)
    sites = list(dict.fromkeys(re.findall(r"\{closure@[^}]+\}", source)))
    need(len(sites)==2,"propose filter closures")
    tc_test=run(p,p+"::{closure#0}",f"(_1: {sites[0]}, _2: &TimeoutCert) -> bool",
                {"_1":"capture:view","_2":"tc"},"expr")
    lock_test=run(p,p+"::{closure#1}",f"(_1: {sites[1]}, _2: &&Qc) -> bool",
                  {"_1":"lockClosure","_2":"lock"},"expr")
    prop=run(p,p,sig,{"_1":"core"},"ops",sites)
    budget=run("round","update_t_max",sig,{"_1":"core"},"ops")
    fault=run("mod","local_fault","(_1: &mut Core, _2: LocalFault) -> ()",{"_1":"core","_2":"fault"},"ops")
    halt=run("mod","halt","(_1: &mut Core, _2: HaltReason) -> ()",{"_1":"core","_2":"reason"},"ops")
    return _reset_program(mir) + f"""
inductive EntryFault where
  | tooTight (required : UInt64)
  | conflict (height : UInt64)
  deriving Repr, DecidableEq

/-- Each tag identifies a write, a direct action push or a call on the given path. -/
inductive LeafOp where
  | setCap (effective : UInt64) | setReported (required : UInt64)
  | pushFault (f : EntryFault) | setHalted | pushHalt
  | schedule (atTime : UInt64) | requestBuild | proposeHeld | repropose | wantHeld
  deriving Repr, DecidableEq

def localFaultOps (fault : EntryFault) : List LeafOp := {fault}

def haltOps (halted : Bool) : List LeafOp := {halt}

/-- effective_t_max and t_req_nominal supply the effective and required values. -/
def budgetOps (effective oldCap required limit previous : UInt64) : List LeafOp :=
  {budget}

/-- Filter used for the certificate, including checked successor arithmetic. -/
def usableTC (high : Option UInt64) (view : UInt64) : Bool :=
  high.any fun tcView => {tc_test}

def usableLock : Bool := {lock_test}

/-- `hasLock` and `hasBody` are the certificate and store lookup results.
`scheduledAt` is the value returned by the pacemaker for this entry. -/
def proposalOps (eligible : Bool) (view scheduledAt : UInt64) (tcView : Option UInt64)
    (hasLock hasBody : Bool) : List LeafOp :=
  {prop}
"""


def _reset_program(mir):
    """Carry every reset_view field assignment and collection operation into Lean."""
    from types import SimpleNamespace
    from sumeragi_reducer_mir import method

    body = method(mir, ROUND_PATH, "reset_view", "(_1: &mut Core) -> ()")
    graph = checked_graph(body)
    lib = SimpleNamespace(items={"reset_view": graph}, visited={"reset_view":set()},
                          layouts={"Core":fields(mir,"Core")})
    class Reset(Trace):
        def rhs(self, raw):
            if raw=="Build::Idle":
                return "idle"
            if raw=="std::option::Option::<(Hash32, ProposalAdmission)>::None":
                return "none"
            return super().rhs(raw)
    def call(st, name, args):
        places = {"BTreeSet::<u32>::clear": "core.repushed",
                  "BTreeSet::<types::PublicKey>::clear":"core.request_pushed"}
        require(name in places and args==[places[name]], (name,args))
        st.effects.append(("write",args[0],"empty"))
        return "unit"
    run=Reset(lib,"reset_view",["self"],impossible,call)
    require(run.run()=="unit" and lib.visited["reset_view"]==graph.keys(), "reset_view CFG")
    return "\n/-- The writes made by reset_view, in order. -/\ndef resetOps : List Op :=\n  "+show_ops(run.effects)+"\n"


def maintenance_program(lib):
    """Run construction and the two entry-pruning helpers, including anchoring."""
    def collection(st, raw, args):
        n = closure_name(lib, raw)
        if n == "BTreeMap::<(u64, VoteKind), std::vec::Vec<std::option::Option<Vote>>>::new":
            args_are(args)
            return "empty"
        if n == "Core::needed_bodies":
            require(len(args)==2 and args[0]=="self" and args[1] in ("true","false"),args)
            return term("needed",args[1])
        if n in ("BTreeMap::<Hash32, AvailableBody>::retain::<prune_bodies::{closure#0}>",
                 "BTreeMap::<Hash32, Want>::retain::<prune_bodies::{closure#1}>"):
            field, cl = args
            require(field in ("core.blocks","core.wants") and isinstance(cl,tuple) and cl[0]=="closure" and len(cl)==3, args)
            decision=application(lib,cl[1],[term("closureEnv",cl[2]),"hash","borrowed"],impossible,collection)
            require(decision==term("contains",cl[2],"hash"),decision)
            st.effects.append(("write",field,term("retain",decision)))
            return "unit"
        if n == "<std::vec::Vec<Hash32> as Deref>::deref":
            require(len(args)==1,n)
            return args[0]
        if n == "core::slice::<impl [Hash32]>::contains":
            require(len(args)==2,n)
            return term("contains",*args)
        return impossible(n,args)
    pools=application(lib,"new",["n"],impossible,collection)
    require(pools==term("pool","n","empty"),pools)
    bodies=Trace(lib,"prune_bodies",["self"],impossible,collection)
    require(bodies.run()=="unit","prune return")
    body_expr = show_ops(bodies.effects)

    def probe(st,raw,a):
        n=closure_name(lib,raw)
        if n == "Core::any_unanchored":
            args_are(a,"self")
            return "hasUnanchored"
        if n=="Core::config":
            args_are(a,"self","nextHeight")
            return "configLookup"
        if n=="core::num::<impl u64>::saturating_add":
            require(a[0]==term("attr","core.tip","height") and a[1] in ("2","3"),a)
            return "nextHeight" if a[1]=="2" else "newFloor"
        if n=="<std::option::Option<EpochId> as PartialEq>::ne":
            args_are(a,"core.probe_epoch",term("some",term("attr","epoch","id")))
            return "changedEpoch"
        if n=="<Committee as Clone>::clone":
            args_are(a,term("attr","config","committee"))
            return "committee"
        if n=="Committee::contains":
            args_are(a,"committee","pk")
            return "member"
        if n=="BTreeMap::<types::PublicKey, u64>::clear":
            args_are(a,"core.probe")
            st.effects.append(("clear",))
            return "unit"
        if n=="BTreeMap::<types::PublicKey, u64>::retain::<prune_probe::{closure#0}>":
            args_are(a,"core.probe",term("closure","prune_probe::{closure#0}","committee"))
            predicate=application(lib,a[1][1],[term("closureEnv","committee"),"pk","height"],impossible,probe)
            require(predicate=="member",predicate)
            st.effects.append(("retain",))
            return "unit"
        if n=="intake::<impl Core>::check_anchoring":
            args_are(a,"self")
            st.effects.append(("anchor",))
            return "unit"
        if n=="<std::slice::Iter<'_, machine::LocalKey> as Iterator>::any::<any_unanchored::{closure#0}>":
            args_are(a,"core.keys",term("closure","any_unanchored::{closure#0}"))
            val=application(lib,a[1][1],[term("closureEnv"),"k"],impossible,probe)
            return term("lean","(keys.any (fun k => "+key_lean(val)+"))")
        if n=="<std::slice::Iter<'_, machine::LocalKey> as Iterator>::map::<types::PublicKey, check_anchoring::{closure#0}>":
            args_are(a,"core.keys",term("closure","check_anchoring::{closure#0}"))
            val=application(lib,a[1][1],[term("closureEnv"),"k"],impossible,probe)
            return term("lean","(keys.map (fun k => "+key_lean(val)+"))")
        if n=="<std::iter::Map<std::slice::Iter<'_, machine::LocalKey>, check_anchoring::{closure#0}> as Iterator>::collect::<std::vec::Vec<types::PublicKey>>":
            require(len(a)==1,n)
            return a[0]
        if n=="<std::vec::Vec<types::PublicKey> as Deref>::deref":
            require(len(a)==1,n)
            return a[0]
        if n=="core::slice::<impl [types::PublicKey]>::contains":
            require(len(a)==2,n)
            return term("lean",f"({key_lean(a[0])}.contains {key_lean(a[1])})")
        if n=="anchored::<check_anchoring::{closure#1}>":
            args_are(a[:1],term("attr","config","committee"))
            args_are(a[2:],"core.probe",term("attr","core.tip","height"))
            cl=a[1]
            require(cl[:2]==("closure","check_anchoring::{closure#1}"),cl)
            own=application(lib,cl[1],[term("closureEnv",*cl[2:]),"pk"],impossible,probe)
            st.quorum=f"anchored c.committee (fun pk => {key_lean(own)}) probe tip"
            return "enough"
        if n=="<u64 as std::cmp::Ord>::max":
            require(len(a)==2,n)
            return term("lean",f"(max {key_lean(a[0])} {key_lean(a[1])})")
        if n=="<&mut std::vec::Vec<machine::LocalKey> as IntoIterator>::into_iter":
            args_are(a,"core.keys")
            return "keyIter"
        if n=="<std::slice::IterMut<'_, machine::LocalKey> as Iterator>::next":
            args_are(a,"keyIter")
            st.loops[st.pc]="step"
            return "iterNext"
        return key_call(st,n,a)

    any_unanchored=key_lean(application(lib,"any_unanchored",["self"],impossible,probe))
    tests=["hasUnanchored",term("discriminant","configLookup"),"changedEpoch","enough",
           term("discriminant","iterNext"),term("attr","k","unanchored")]
    inner,steps,quorums={}, {}, set()
    def element(tag,obj,index):
        if tag=="Some" and index==0:
            if obj=="configLookup": return "config"
            if obj=="iterNext": return "k"
        return impossible(tag,obj,index)
    for bits in values(tests):
        guards=dict(zip(tests,bits))
        st=Trace(lib,"check_anchoring",["self"],lambda k: guards[k],probe)
        st.loops={}
        st.variant=element
        result=st.run()
        if hasattr(st,"quorum"):
            quorums.add(st.quorum)
        if result=="step":
            changes=[]
            for op,field,val in st.effects:
                require(op=="write" and field[:2]==("attr","k") and field[2] in ("unanchored","abstain_below"),field)
                lean_name="unanchored" if field[2]=="unanchored" else "abstain"
                changes.append(f"{lean_name} := {key_lean(val)}")
            branch = "{ k with "+", ".join(changes)+" }" if changes else "k"
            require(bits[-1] not in steps or steps[bits[-1]]==branch,bits)
            steps[bits[-1]]=branch
        else:
            require(result=="unit" and st.effects in ([],[("clear",)]),st.effects)
            looped=bool(st.loops)
            branch="("+("promoted" if looped else "keys")+", "+("[]" if st.effects else "probe")+")"
            require(bits[:4] not in inner or inner[bits[:4]]==branch,bits)
            inner[bits[:4]]=branch
    require(len(quorums)==1,quorums)
    coefs=[any_unanchored,"", "(probeEpoch != some c.epoch.id)",quorums.pop()]
    new_key=lean_if("k.unanchored",steps[True],steps[False])
    inner_rows={}
    for ready in (True,False):
        inner_rows[ready]=tree([coefs[i] for i in (0,2,3)],{(k[0],k[2],k[3]):v for k,v in inner.items() if k[1]==ready})

    outer={}
    for bits in values(tests[:3]):
        guards=dict(zip(tests[:3],bits))
        st=Trace(lib,"prune_probe",["self"],lambda k:guards[k],probe)
        st.variant=element
        require(st.run()=="unit","prune_probe result")
        keys,rows="keys","probe"
        for effect in st.effects:
            if effect==("clear",):
                rows="([] : List (Nat × UInt64))"
            elif effect==("retain",):
                rows=f"({rows}.filter (fun p => c.committee.contains p.1))"
            elif effect==("anchor",):
                require(keys=="keys","multiple anchor calls")
                call=f"(checkAnchoring keys {rows} tip next probeEpoch anchored)"
                keys,rows=call+".1",call+".2"
            else:
                impossible(effect)
        outer[bits]=f"({keys}, {rows})"
    outer_rows={}
    for ready in (True,False):
        outer_rows[ready]=tree([coefs[0],coefs[2]],{(k[0],k[2]):v for k,v in outer.items() if k[1]==ready})
    sig="""(keys : List Key) (probe : List (Nat × UInt64)) (tip : UInt64)
    (next : Option AppliedNotice.Config) (probeEpoch : Option AppliedNotice.EpochId)
    (anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool) :
    List Key × List (Nat × UInt64)"""
    return f"""/-- Only the two body maps are filtered, using the results of needed_bodies in order. -/
def pruneBodyOps : List Op := {body_expr}

/-- next is the configuration at the saturating tip-plus-two index. -/
def checkAnchoring {sig} :=
  let newFloor := TipWindow.sat tip 3
  let promoted := keys.map (fun k => {new_key})
  match next with
  | none => {inner_rows[False]}
  | some c => {inner_rows[True]}

def pruneProbe {sig} :=
  match next with
  | none => {outer_rows[False]}
  | some c => {outer_rows[True]}
"""


def restore_round_program(mir):
    reducer.check_signature_clones(mir)

    path = "crates/iroha_sumeragi/src/machine/restart.rs"
    top = "restore_round"
    header = re.compile(r"^fn restart::<impl at " + re.escape(path) +
                        r":[\d: ]+>::(restore_round(?:::\{closure#\d+\})?)\(([^\n]*)\) -> (.+) \{$", re.M)
    graphs, closures, visited = {}, {}, {}
    for hit in header.finditer(mir):
        name, args, ty = hit.groups()
        if name == top:
            require(args == "_1: &mut Core, _2: SafetyRecord" and ty == "()", hit[0])
        else:
            cap = re.search(r"\{closure@[^}]+\}", args)
            require(cap and cap[0] not in closures, args)
            closures[cap[0]] = name
        require(name not in graphs, name)
        end = mir.find("\n}", hit.end())
        require(end > hit.end(), name)
        graphs[name] = checked_graph(mir[hit.start():end+2])
        visited[name] = set()
    owners = {"core":"Core", "record":"SafetyRecord", "core.mine":"Mine", "lock":"Qc",
              "wantedQc":"Qc", "proposal":"RecordedProposal", "timeout":"RecordedTimeout",
              "prepare":"RecordedVote"}
    layouts = {ty:{i:k for k,i in fields(mir, ty).items()} for ty in set(owners.values())}
    # Let-bind shared effect sequences to preserve CFG joins without exponential output.
    nodes = []
    indexes = {}
    def node(code):
        if code == "[]":
            return code
        if code not in indexes:
            indexes[code] = len(nodes)
            nodes.append(code)
        return f"s{indexes[code]}"
    def cat(left, right):
        if left == "[]": return right
        if right == "[]": return left
        return node(left + " ++ " + right)
    def branch(test, yes, no):
        if test in ("true","false"): return yes if test=="true" else no
        if yes == no: return yes
        return node(f"if {test} then {yes} else {no}")
    def op(action, field, value=None):
        args = " " + json.dumps(field)
        if value is not None: args += " " + json.dumps(value)
        return node("[." + action + args + "]")
    def atom(v):
        return "(" + v + ")" if " " in v else v
    # Present predicates are tied to the exact observed value. In particular the
    # high QC after prepare recovery and the three fresh liveness queries can change.
    present = {"me?":"r.signer", "record.high_tc":"r.highTc.isSome", "record.lock":"r.lock.isSome",
               "record.parent_commit_qc":"r.parentQC", "record.prepare_signature":"r.signedPrepare",
               "record.timeout":"r.timeout.isSome", "record.prepare":"r.prepare.isSome",
               "record.proposal":"r.proposal.isSome", "core.high_pqc":"r.highAfterPrepare",
               "builtTimeout":"r.builtTimeout", "recordedVote":"r.recordedVote", "none":"false"}
    payload = {"me?":"me","record.high_tc":"tc","record.lock":"lock",
               "record.parent_commit_qc":"parent","record.timeout":"timeout","record.prepare":"prepare",
               "record.proposal":"proposal","core.high_pqc":"wantedQc",
               "builtTimeout":"timeoutVote","recordedVote":"vote"}
    def opt(condition, inner): return ("opt",condition,inner)
    def has(v):
        if isinstance(v,tuple) and v[0]=="opt": return v[1]
        require(v in present, ("option predicate",v))
        return present[v]
    def member(v):
        if isinstance(v,tuple) and v[0]=="opt": return v[2]
        require(v in payload, ("option payload",v))
        return payload[v]
    def both(a,b):
        if a=="true": return b
        if b=="true": return a
        if a=="false" or b=="false": return "false"
        return f"({a} && {b})"
    def combine_ret(cond, yes, no):
        if yes==no: return yes
        if yes in ("true","false") and no in ("true","false"):
            return cond if yes=="true" else "!"+atom(cond)
        if yes=="none" or no=="none":
            known = no if yes=="none" else yes
            return opt(both("!"+atom(cond) if yes=="none" else cond,has(known)),member(known))
        raise Unsupported(f"unsupported restore result join {yes} {no}")

    memo = {}
    tails = set()
    height_sources = set()
    live = {}
    for name, graph in graphs.items():
        # Retain the local values a successor may read; this gives SSA-equivalent
        # memoization at the large number of reconvergent Rust conditionals.
        live[name] = {pc:set() for pc in graph}
        changed=True
        while changed:
            changed=False
            for pc,code in reversed(graph.items()):
                after = set().union(*(live[name].get(t,set()) for t in re.findall(r"\bbb\d+\b",code[-1])))
                if code[-1]=="return;": after.add("_0")
                for line in reversed(code):
                    assigned = re.match(r"^(_\d+) = ",line)
                    if assigned: after.discard(assigned[1])
                    after.update(re.findall(r"\b_\d+\b",line[assigned.end():] if assigned else line))
                if after!=live[name][pc]:
                    live[name][pc]=after; changed=True

    def visit(name, pc, env, remain, ancestors):
        graph = graphs[name]
        require(pc in graph, (name,pc))
        locals_now = {v:env[v] for v in live[name][pc] if v in env}
        key = (name,pc,tuple(sorted(locals_now.items())),remain)
        require(key not in ancestors, ("unconsumed iterator or cycle",name,pc))
        if key in memo: return memo[key]
        env = locals_now
        visited[name].add(pc)
        trace = "[]"
        stage_prefix = None
        def read(raw):
            v = re.sub(r"^(?:no_retag copy |copy |move |&mut |&|const )","",raw)
            if v in env: return env[v]
            if v in ("true","false"): return v
            if m := re.fullmatch(r"(\d+)_u(?:8|64)",v): return m[1]
            if m := re.fullmatch(r"\(\*(.+)\)",v): return read(m[1])
            if m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)",v):
                base,i,ty=m[1],int(m[2]),m[3]
                if down := re.fullmatch(r"\((.+) as Some\)",base):
                    require(i==0,v)
                    return member(read(down[1]))
                owner = read(base)
                if isinstance(owner,tuple) and owner[0]=="env":
                    require(i<len(owner)-1,v); return owner[i+1]
                if owner=="core.crypto" and i==0 and ty=="std::ptr::Unique<dyn crypto::Crypto>":
                    return "cryptoPtr"
                require(owner in owners and i in layouts[owners[owner]], (owner,i,ty))
                return owner+"."+layouts[owners[owner]][i]
            raise Unsupported(f"restore {name} {pc}: operand {raw}")
        def value(raw):
            if raw in ("HaltReason::SafetyRecordInconsistent","VoteKind::Prepare"):
                return raw.rsplit("::",1)[1]
            if m:=re.fullmatch(r"(\{closure@[^}]+\}) \{ (.+) \}",raw):
                require(m[1] in closures, raw)
                caps=part(m[2])
                require(all(re.fullmatch(r"\w+: .+",c) for c in caps),raw)
                return ("closure",closures[m[1]],*(read(c.split(": ",1)[1]) for c in caps))
            if m:=re.fullmatch(r"copy (.+) as \*const dyn crypto::Crypto \(BoxDerefTransmute\)",raw):
                require(read(m[1])=="cryptoPtr",raw); return "crypto"
            if m:=re.fullmatch(r"discriminant\((.+)\)",raw): return has(read(m[1]))
            if m:=re.fullmatch(r"(Gt|Ge|Lt|Le|Eq|Ne)\((.+), (.+)\)",raw):
                a,b=read(m[2]),read(m[3])
                predicates={"resumed":"resolved", "core.view":"r.oldView", "lock.view":"r.lock.getD 0",
                            "prepare.view":"r.prepare.getD 0","proposal.view":"r.proposal.getD 0"}
                require(a in predicates and b in predicates, (a,b))
                operator={"Gt":">","Ge":"≥","Lt":"<","Le":"≤","Eq":"=","Ne":"≠"}[m[1]]
                return f"(decide ({atom(predicates[a])} {operator} {atom(predicates[b])}))"
            if m:=re.fullmatch(r"Not\((.+)\)",raw):
                a=read(m[1]); return "true" if a=="false" else "false" if a=="true" else "!("+a+")"
            if m:=re.fullmatch(r"std::option::Option::<(?:u64|Hash32|SafetyRecord)>::Some\((.+)\)",raw):
                return ("some",read(m[1]))
            if raw=="std::option::Option::<Vote>::None": return "none"
            if m:=re.fullmatch(r"\(((?:move|copy) _\d+, (?:move|copy) _\d+)\)",raw):
                return ("tuple",*(read(a) for a in m[1].split(", ")))
            return read(raw)
        def call(fn,args):
            """Return register value, ordered effects, and remaining cache items."""
            keep=remain
            def check(expected): require(tuple(args)==tuple(expected),(fn,args,expected))
            direct = {
                "restart::<impl Core>::record_matches_tip":(("core","record"),"r.«matches»", "record_matches_tip"),
                "Core::signer":(("core",),"me?", "signer"),
                "Core::halt":(("core","SafetyRecordInconsistent"),"unit","halt_inconsistent"),
                "TimeoutCert::digest":(("tc","crypto"),"digest","timeout_digest"),
                "CertCache::insert":(("core.cert_cache","digest"),"unit","cache_timeout"),
                "SafetyRecord::resume_view":(("record",),"resumed","resume_view"),
                "SafetyRecord::timeout_view":(("record",),"timeoutView","timeout_view"),
                "Topology::round":(("core.topo","resumed"),"round","round"),
                "types::Bitmap::ones":(("lock.signers",),"signers","bitmap_ones"),
                "Round::in_set_b":(("round","index"),"setB","in_set_b"),
                "timeout::<impl Core>::build_timeout":(("core","me","timeout.view","timeout.high_pqc"),"builtTimeout","build_timeout"),
                "std::vec::Vec::<types::PublicKey>::new":((),"empty",""),
                "votes::<impl Core>::record_vote":(("core","me","Prepare",("tuple","prepare.block_hash","prepare.result")),"recordedVote","record_vote"),
                "Core::signer_keys":(("core","wantedQc"),"sources","signer_keys"),
                "propose::<impl Core>::propose":(("core",),"unit","propose"),
                "votes::<impl Core>::pool_insert":(("core","vote"),"unit","pool_insert"),
                "timeout::<impl Core>::timeout_insert":(("core","timeoutVote"),"unit","timeout_insert"),
                "votes::<impl Core>::try_commit":(("core",),"unit","try_commit"),
            }
            if fn in direct:
                expected,ret,label=direct[fn]; check(expected)
                return ret,op("call",label) if label else "[]",keep
            if fn=="Core::same_height":
                require(len(args)==2 and args[0]=="core" and isinstance(args[1],tuple)
                        and args[1][:2]==("heightRead",top),args)
                height_sources.add(args[1])
                where = {"restore_round::{closure#6}":("r.voteLive","same_height_vote"),
                         "restore_round::{closure#7}":("r.timeoutLive","same_height_timeout"),
                         top:("r.commitLive","same_height_commit")}
                require(name in where,name)
                guard,label=where[name]
                return guard,op("call",label),keep
            if fn=="machine::sync::<impl Core>::want":
                require(len(args)==4 and args[0]=="core" and isinstance(args[2],tuple)
                        and args[2][0]=="heightRead",args)
                tag = {("prepare.block_hash","empty"):"want_prepare",("wantedQc.block_hash","sources"):"want_lock",
                       ("proposal.block_hash","empty"):"want_proposal"}.get((args[1],args[3]))
                require(tag, args); return "unit",op("call",tag),keep
            if m:=re.fullmatch(r"<std::option::Option<(Qc|TimeoutCert|Box<TimeoutCert>|TimeoutVote)> as Clone>::clone_from",fn):
                expected={"Qc":("core.high_pqc","record.lock"),"TimeoutCert":("core.high_tc","record.high_tc"),
                          "Box<TimeoutCert>":("core.alternate_tc","record.alternate_tc"),
                          "TimeoutVote":("core.mine.timeout","builtTimeout")}[m[1]]
                if m[1]=="TimeoutVote":
                    require(args[0]==expected[0] and member(args[1])=="timeoutVote",args)
                else: check(expected)
                return "unit",op("write",expected[0][5:],expected[1]),keep
            if m:=re.fullmatch(r"<std::option::Option<(RecordedTimeout|RecordedProposal|Qc)> as Clone>::clone",fn):
                check(({"RecordedTimeout":"record.timeout","RecordedProposal":"record.proposal","Qc":"core.high_pqc"}[m[1]],))
                return args[0],"[]",keep
            if fn=="std::option::Option::<&Qc>::as_ref" or fn=="std::option::Option::<Qc>::as_ref":
                check(("record.lock",)); return args[0],"[]",keep
            if fn=="<std::option::Option<IndividualWire> as Clone>::clone":
                check(("record.prepare_signature",)); return args[0],"[]",keep
            if fn=="std::option::Option::<IndividualWire>::is_some":
                check(("record.prepare_signature",)); return has(args[0]),"[]",keep
            if fn=="std::option::Option::<Qc>::iter":
                require(len(args)==1 and args[0] in ("record.lock","record.parent_commit_qc"),args)
                return ("iter",args[0]),"[]",keep
            if fn=="<std::option::Iter<'_, Qc> as Iterator>::chain::<std::option::Iter<'_, Qc>>":
                require(len(args)==2 and all(isinstance(x,tuple) and x[0]=="iter" for x in args),args)
                return ("chain",args[0][1],args[1][1]),"[]",keep
            if fn=="<std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as IntoIterator>::into_iter":
                require(len(args)==1 and args[0][0]=="chain" and keep==-1,args)
                return args[0],"[]",0
            if fn=="<std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as Iterator>::next":
                require(len(args)==1 and args[0][0]=="chain",args)
                stream=[v for v in args[0][1:] if v in cache_inputs]
                require(0<=keep<=len(stream),"iteration after exhaustion")
                if keep==len(stream): return opt("false","exhausted"),"[]",keep+1
                return opt("true",("cacheRow",stream[keep])),"[]",keep+1
            if fn=="Core::cache_cert_qc":
                require(len(args)==2 and args[0]=="core" and args[1][0]=="cacheRow",args)
                v=args[1][1]; return "unit",op("call","cache_"+member(v)),keep
            if fn=="<u8 as std::cmp::Ord>::max":
                require(len(args)==2 and args[0]=="core.stage" and args[1].isdigit(),args)
                return "max(stage,"+args[1]+")","[]",keep
            if m:=re.fullmatch(r"std::option::Option::<(?:&Qc|Vote|TimeoutVote|RecordedVote|RecordedProposal|RecordedTimeout)>::(filter|and_then)::<(?:TimeoutVote, |Vote, )?(\{closure@[^}]+\})>",fn):
                require(len(args)==2 and args[1][0]=="closure" and args[1][1]==closures.get(m[2]),args)
                optval,cl=args
                log,res=visit(cl[1],"bb0",{"_1":("env",*cl[2:]),"_2":member(optval)},-1,set())
                eff=branch(has(optval),log,"[]")
                if m[1]=="filter": return opt(both(has(optval),res),member(optval)),eff,keep
                return opt(both(has(optval),has(res)),member(res)),eff,keep
            if re.fullmatch(r"<FlatMap<Enumerate<std::slice::Iter<'_, u8>>, std::iter::Map<Filter<std::ops::Range<u32>, \{closure@crates/iroha_sumeragi/src/types\.rs:[\d: ]+\}>, \{closure@crates/iroha_sumeragi/src/types\.rs:[\d: ]+\}>, \{closure@crates/iroha_sumeragi/src/types\.rs:[\d: ]+\}> as Iterator>::any::<\{closure@[^}]+\}>",fn):
                cap = re.search(r"::any::<(\{closure@[^}]+\})>",fn)[1]
                require(len(args)==2 and args[0]=="signers" and args[1][:2]==("closure",closures[cap]),args)
                cl=args[1]
                log,res=visit(cl[1],"bb0",{"_1":("env",*cl[2:]),"_2":"index"},-1,set())
                require(res=="setB" and log==op("call","in_set_b"),res)
                return "r.setB",op("call","any_signer_in_set_b"),keep
            raise Unsupported(f"uninterpreted restore call {fn} {args}")
        code=graph[pc]
        for line in code[:-1]:
            m=re.fullmatch(r"(.+?) = (.+);",line)
            require(m,line); dest,raw=m.groups(); x=value(raw)
            if re.fullmatch(r"_\d+",dest):
                if x=="core.height" and raw.startswith("copy "):
                    x=("heightRead",name,pc,dest)
                    trace=cat(trace,op("call","read_height_"+name+"_"+pc+"_"+dest))
                env[dest]=x
            else:
                fld=read(dest)
                require(fld.startswith("core."),fld)
                text=("some("+x[1]+")") if isinstance(x,tuple) and x[0]=="some" else x
                require(isinstance(text,str),text)
                trace=cat(trace,op("write",fld[5:],text))
                if (name, fld, text)==(top, "core.stage", "core.hint"):
                    require(stage_prefix is None, "ambiguous restore checkpoint")
                    stage_prefix, trace = trace, "[]"
        last=code[-1]
        def go(dest):
            return visit(name,dest,env.copy(),remain,ancestors|{key})
        if last=="return;":
            result="[]",env.get("_0","unit")
        elif (m:=re.fullmatch(r"goto -> (bb\d+);",last)): result=go(m[1])
        elif (m:=re.fullmatch(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];",last)):
            read(m[1]); result=go(m[2])
        elif (m:=re.fullmatch(r"switchInt\((.+)\) -> \[(.+)\];",last)):
            cond=read(m[1]); arms=dict(p.split(": ") for p in m[2].split(", "))
            require(len(arms)==len(m[2].split(", ")) and set(arms) in ({"0","1","otherwise"},{"0","otherwise"}),last)
            if "1" in arms:
                bad=arms["otherwise"]; require(graph.get(bad)==["unreachable;"],last); visited[name].add(bad)
            take=arms.get("1",arms["otherwise"])
            if cond in ("true","false"):
                result=go(take if cond=="true" else arms["0"])
            else:
                yes,ret1=go(take); no,ret0=go(arms["0"])
                result=branch(cond,yes,no),combine_ret(cond,ret1,ret0)
        else:
            m=re.fullmatch(r"(_\d+) = (.+) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];",last)
            require(m,(name,pc,last)); dest,expr,nxt=m.groups()
            pos=re.search(r"\((?=move |copy |const |\)$)",expr)
            require(pos,expr); fn=expr[:pos.start()]
            argv=[read(a) for a in part(expr[pos.end():-1])]
            env[dest],extra,remain=call(fn,argv)
            trace=cat(trace,extra); result=go(nxt)
        final=cat(trace,result[0]),result[1]
        if stage_prefix is not None:
            require(final[1]=="unit","restore checkpoint must lead to unit return")
            tails.add(final[0])
            final=cat(stage_prefix,"stageTail"),"unit"
        memo[key]=final; return final
    choices={}
    for lock in (False,True):
        for parent in (False,True):
            cache_inputs=set()
            if lock: cache_inputs.add("record.lock")
            if parent: cache_inputs.add("record.parent_commit_qc")
            memo.clear()
            choices[lock,parent],ret=visit(top,"bb0",{"_1":"core","_2":"record"},-1,set())
            require(ret=="unit",ret)
    log=branch("r.lock.isSome",branch("r.parentQC",choices[True,True],choices[True,False]),
               branch("r.parentQC",choices[False,True],choices[False,False]))
    require(len(height_sources)==1,"re-entry filters and final commit use different captured heights")
    _,_,source_pc,source_local=height_sources.pop()
    capture="read_height_"+top+"_"+source_pc+"_"+source_local
    # Rename only the unique, provenance-checked common height source; keep
    # its position in the trace even when the two proposal arms reconverge.
    for i,node_text in enumerate(nodes):
        nodes[i]=node_text.replace(json.dumps(capture),json.dumps("capture_height"))
    for name,g in graphs.items():
        require(visited[name]==set(g),(name,"uninterpreted restore blocks",set(g)-visited[name]))
    # Reference only the live templates; construction of a pure closure may
    # have interned helper nodes that do not appear in the enclosing trace.
    require(len(tails)==1,"restore checkpoint has no unique continuation")
    tail=tails.pop()
    def render(root):
        used=set()
        def mark(n):
            if n not in used:
                used.add(n)
                for k in re.findall(r"\bs(\d+)\b",nodes[n]): mark(int(k))
        mark(int(root[1:]))
        return "".join(f"  let s{n} : List Op := {nodes[n]}\n" for n in sorted(used))+"  "+root+"\n"
    return """structure RestoreSignals where
  «matches» : Bool
  signer : Bool
  parentQC : Bool
  proposal : Option UInt64
  prepare : Option UInt64
  timeout : Option UInt64
  lock : Option UInt64
  highTc : Option UInt64
  oldView : UInt64
  setB : Bool
  signedPrepare : Bool
  builtTimeout : Bool
  recordedVote : Bool
  highAfterPrepare : Bool
  voteLive : Bool
  timeoutLive : Bool
  commitLive : Bool
  deriving DecidableEq, Repr

/-- Enter the supplied continuation after writing the stage hint; early returns omit it. -/
def restoreCheckpointWith (r : RestoreSignals) (stageTail : List Op) : List Op :=
  let resolved := resumeView r.proposal r.prepare r.timeout r.lock r.highTc
"""+render(log)+"""
/-- Normal-return prefix ending at the stage-hint write or an earlier return. -/
def restoreCheckpointOps (r : RestoreSignals) := restoreCheckpointWith r []

/-- Compiled continuation, with distinct same-height responses at the three call sites. -/
def restoreRemainder (r : RestoreSignals) : List Op :=
  let resolved := resumeView r.proposal r.prepare r.timeout r.lock r.highTc
"""+render(tail)+"""
/-- All ordered normal-return operations. -/
def restoreOps (r : RestoreSignals) := restoreCheckpointWith r (restoreRemainder r)
"""


def generate(mir):
    try:
        lib=Functions(mir)
        fragments=[entry_functions(lib), key_functions(lib), signer_program(mir),
                   resume_view_program(mir), _leaf_programs(mir), maintenance_program(lib), restore_round_program(mir)]
        lib.audit()
    except (KeyError, IndexError, TypeError) as e:
        raise Unsupported(f"unexpected symbolic entry operand: {e}") from e
    return ("import Sumeragi.HeightResume\n\n"
            "/-! Generated from the reducer MIR. Control flow and projection of normal-return effects. -/\n"
            "namespace Sumeragi.CompiledEnter\n\n" + "\n\n".join(fragments) +
            "\n\nend Sumeragi.CompiledEnter\n")


def main(argv=None):
    parser=argparse.ArgumentParser(description=__doc__)
    mode=parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check",action="store_true")
    mode.add_argument("--refresh",action="store_true")
    parser.add_argument("--mir",type=Path,help="retained production library MIR")
    opts=parser.parse_args(argv)
    source=generate(opts.mir.read_text() if opts.mir else reducer.compile_mir())
    previous=OUTPUT.read_text() if OUTPUT.exists() else None
    if opts.refresh:
        if previous != source:
            OUTPUT.write_text(source)
    elif previous != source:
        raise SystemExit("Compiled entry program differs: "+OUTPUT.name)
    else:
        print("Production reducer MIR matches the height-entry program.")


if __name__=="__main__":
    main()
