"""Lower `SafetyRecord::check_consistency` and the tail of `SafetyRecord::decode` from the
production reducer's dev-profile MIR, and inventory the producers of every restored record.

`check_consistency` (`crates/iroha_sumeragi/src/safety.rs`) and its twelve closures are lowered
by a symbolic tree walk: a Boolean switch becomes a conditional that is folded into `&&`/`||`
where both arms agree on the continuation, a discriminant switch becomes a Lean `match`, and
every call must be in the interpreted table below. `Option::is_none_or` is `Option.all`, the
derived `PartialEq` of `VoteKind`, `Hash32`, `EpochId` and `Option<u64>` is equality of the
modelled fields, and `u64::checked_sub` is `checkedSub`. `TimeoutCert::permits_fresh_with`
uses the same checked operands as the received proposal. `PublicKey::is_well_formed`,
`message::check_qc(..).is_ok()` and `message::check_tc(..).is_ok()` stay named observations
(`Checks`): no consumer needs their length bounds.

`SafetyRecord::decode` is lowered from the block that calls `check_consistency` on the
envelope's record to every return: its prefix (size, checksum, canonical decode, protocol
identities) is the observation `frame`. The translator checks that the prefix assigns the
result only errors, that no `Ok` is reachable from the entry without passing that block, and
that the record checked is `move (envelope.2)` of the canonical decode.

The inventory (fail closed on any change) lists every caller of `decode`,
`check_consistency`, `read_record`, `recommit_candidate`, `check_recommit`, `take_restore` and
`restore_round`, and every function that writes, drops or mutably borrows `LocalKey.restore`,
mutably borrows or replaces `Core.keys`, or builds a `LocalKey` or `Core` aggregate, with the
values written at the reviewed sites, and pins `enter_height`'s argument of `restore_round` to
the `Some` payload of `take_restore()`. Cleanup blocks are checked for drop glue only
(`checked_graph`); every normal block of a walked item must be visited or `unreachable`.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

from isi_catalog import ROOT
import sumeragi_reducer_mir as reducer
import sumeragi_justify_mir as justify
from sumeragi_reducer_mir import Unsupported, blocks, fields
from sumeragi_enter_mir import part

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledRecordCheckProgram.lean"
SAFETY = "crates/iroha_sumeragi/src/safety.rs"


def require(test, detail):
    if not test:
        raise Unsupported(f"unsupported record-check MIR: {detail}")


def item(mir, header):
    hits = list(re.finditer(r"^" + header + r" \{$", mir, re.M))
    require(len(hits) == 1, f"expected one item for {header}: {len(hits)}")
    end = mir.find("\n}", hits[0].end())
    require(end > 0, header)
    return mir[hits[0].start():end + 2]


CLEANUP = re.compile(
    r"resume;|goto -> bb\d+;"
    r"|drop\((?:_\d+|\(\(_\d+ as Some\)\.0: [\w:]+\)|\(_\d+\.\d+: [\w:]+\))\) -> \[return: bb\d+, unwind terminate\(cleanup\)\];"
    r"|switchInt\((?:copy|move) _\d+\) -> \[(?:\d+: bb\d+, )+otherwise: bb\d+\];")


def checked_graph(body):
    """Normal blocks of one item. Cleanup blocks may only drop locals or fields of locals,
    consult drop flags and resume unwinding; every block must be reachable."""
    rows = blocks(body.replace(" (cleanup): {", ": {"))
    cleanup = set(re.findall(r"^    (bb\d+) \(cleanup\):", body, re.M))
    for pc, code in rows.items():
        for line in code:
            if pc in cleanup:
                require(CLEANUP.fullmatch(line), f"cleanup {pc}: {line}")
            if " -> " in line:
                targets = re.findall(r"\bbb\d+\b", line.rsplit(" -> ", 1)[1])
                require(all(t in rows for t in targets), line)
                if pc in cleanup:
                    require(all(t in cleanup for t in targets), line)
    reachable, work = {"bb0"}, ["bb0"]
    while work:
        current = work.pop()
        edges = set(re.findall(r"\bbb\d+\b", rows[current][-1].rsplit(" -> ", 1)[-1]))
        work.extend(edges - reachable)
        reachable.update(edges)
    require(reachable == rows.keys(), f"unreachable blocks: {set(rows) - reachable}")
    return {k: v for k, v in rows.items() if k not in cleanup}


def impl_header(path, name, signature):
    return (r"fn [\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::"
            + re.escape(name) + re.escape(signature))


# ---------------------------------------------------------------------------
# Layouts, from the MIR's own aggregates

LAYOUT_EXPECTED = {
    "SafetyRecord": ["instance", "epoch", "key", "height", "parent_commit_qc", "proposal", "proposal_signature",
                     "prepare", "prepare_signature", "timeout", "lock", "high_tc", "alternate_tc", "first_prepare"],
    "Qc": ["kind", "instance", "epoch", "height", "view", "block_hash", "result", "signers", "agg_sig"],
    "TimeoutCert": ["instance", "epoch", "height", "view", "entries", "agg_sig", "high_pqc"],
    "RecordedTimeout": ["view", "high_pqc"],
    "RecordedProposal": ["view", "block_hash", "justify", "exclusion"],
    "RecordedVote": ["view", "block_hash", "result"],
    "machine::LocalKey": ["pk", "signer", "abstain_below", "unanchored", "restore"],
}

# The decoder observes first_prepare only through prepare_signature_verifies.
# Direct reads in this fragment must still fail closed until translated.
# Rust field -> (Lean projection, type tag, Rust type as the MIR prints it). `Epoch` is the pair
# `(epoch, epochContext)` of `EpochId`.
FIELDS = {
    "Rec": {
        "instance": ("instanceId", "Hash", "types::Hash32"),
        "epoch": (("epoch", "epochContext"), "Epoch", "types::EpochId"),
        "key": ("key", "Key", "types::PublicKey"),
        "height": ("height", "u64", "u64"),
        "parent_commit_qc": ("parentCommitQc", "Opt:Qc", "std::option::Option<message::Qc>"),
        "proposal": ("proposal", "Opt:RProposal", "std::option::Option<safety::RecordedProposal>"),
        "proposal_signature": ("proposalSignature", "Opt:Sig", "std::option::Option<types::signatures::IndividualWire>"),
        "prepare": ("prepare", "Opt:RVote", "std::option::Option<safety::RecordedVote>"),
        "prepare_signature": ("prepareSignature", "Opt:Sig", "std::option::Option<types::signatures::IndividualWire>"),
        "timeout": ("timeout", "Opt:RTimeout", "std::option::Option<safety::RecordedTimeout>"),
        "lock": ("lock", "Opt:Qc", "std::option::Option<message::Qc>"),
        "alternate_tc": ("alternateTc", "Opt:Tc", "std::option::Option<std::boxed::Box<message::TimeoutCert>>"),
        "high_tc": ("highTc", "Opt:Tc", "std::option::Option<message::TimeoutCert>"),
    },
    "Qc": {
        "kind": ("fields.kind", "Kind", "message::VoteKind"),
        "instance": ("fields.instanceId", "Hash", "types::Hash32"),
        "epoch": (("fields.epoch", "fields.epochContext"), "Epoch", "types::EpochId"),
        "height": ("fields.height", "u64", "u64"),
        "view": ("fields.view", "u64", "u64"),
        "block_hash": ("fields.blockHash", "Hash", "types::Hash32"),
    },
    "Tc": {
        "instance": ("instanceId", "Hash", "types::Hash32"),
        "epoch": (("epoch", "epochContext"), "Epoch", "types::EpochId"),
        "height": ("height", "u64", "u64"),
        "view": ("view", "u64", "u64"),
        "high_pqc": ("highPqc", "Opt:Qc", "std::option::Option<message::Qc>"),
    },
    "RTimeout": {
        "view": ("view", "u64", "u64"),
        "high_pqc": ("highPqc", "Opt:Qc", "std::option::Option<message::Qc>"),
    },
    "RProposal": {
        "view": ("view", "u64", "u64"),
        "block_hash": ("blockHash", "Hash", "types::Hash32"),
        "exclusion": ("exclusion", "Opt:Tc", "std::option::Option<std::boxed::Box<message::TimeoutCert>>"),
        "justify": ("justify", "Opt:Tc", "std::option::Option<message::TimeoutCert>"),
    },
}
RUST_OWNER = {"Rec": "SafetyRecord", "Qc": "Qc", "Tc": "TimeoutCert", "RTimeout": "RecordedTimeout",
               "RProposal": "RecordedProposal"}
RUST_REF_TAG = {"&safety::SafetyRecord": "Rec", "&message::Qc": "Qc", "&message::TimeoutCert": "Tc",
                "&safety::RecordedTimeout": "RTimeout", "&safety::RecordedProposal": "RProposal"}
ARG_TAG = {"&Qc": "Qc", "&TimeoutCert": "Tc", "&RecordedTimeout": "RTimeout", "&RecordedProposal": "RProposal"}
# Lean names of captures that are Lean-unfriendly.
RENAME = {"self": "r"}
OPT_INNER = {"IndividualWire": "Sig", "RecordedVote": "RVote", "RecordedProposal": "RProposal",
             "RecordedTimeout": "RTimeout", "Qc": "Qc", "TimeoutCert": "Tc", "&Qc": "Qc",
             "&TimeoutCert": "Tc", "&RecordedTimeout": "RTimeout", "&RecordedProposal": "RProposal"}


def check_layouts(mir):
    for typ, names in LAYOUT_EXPECTED.items():
        got = fields(mir, typ)
        require(got == {n: i for i, n in enumerate(names)}, f"changed {typ} layout: {got}")
    core = fields(mir, "Core")
    require(core.get("keys") == 6, f"changed Core.keys index: {core.get('keys')}")
    return core


# ---------------------------------------------------------------------------
# Boolean terms with folding

T, F = ("lit", True), ("lit", False)


def atom(s):
    return ("atom", s)


def mk_not(a):
    if a == T:
        return F
    if a == F:
        return T
    if a[0] == "not":
        return a[1]
    return ("not", a)


def mk_and(a, b):
    if a == F or b == F:
        return F
    if a == T:
        return b
    if b == T:
        return a
    return ("and", a, b)


def mk_or(a, b):
    if a == T or b == T:
        return T
    if a == F:
        return b
    if b == F:
        return a
    return ("or", a, b)


def is_bool(x):
    return isinstance(x, tuple) and x[0] in ("lit", "atom", "not", "and", "or", "ite")


def mk_ite(c, x, y):
    """`if c then x else y`, folded into `&&`/`||` where the arms share their continuation."""
    if x == y:
        return x
    if c == T:
        return x
    if c == F:
        return y
    if is_bool(x) and is_bool(y):
        if x == T and y == F:
            return c
        if x == F and y == T:
            return mk_not(c)
        if y == F:
            return mk_and(c, x)
        if x == F:
            return mk_and(mk_not(c), y)
        if x == T:
            return mk_or(c, y)
        if y == T:
            return mk_or(mk_not(c), x)
        # `if c then X else (Y && X)` = `(c || Y) && X`.
        if y[0] == "and" and y[2] == x:
            return mk_and(mk_or(c, y[1]), x)
        return ("ite", c, x, y)
    if (isinstance(x, tuple) and isinstance(y, tuple) and x and y and x[0] == "app" and y[0] == "app"
            and x[1] == y[1] and len(x) == len(y)):
        diff = [i for i in range(2, len(x)) if x[i] != y[i]]
        if len(diff) == 1 and is_bool(x[diff[0]]) and is_bool(y[diff[0]]):
            i = diff[0]
            return x[:i] + (mk_ite(c, x[i], y[i]),) + x[i + 1:]
    return ("ite", c, x, y)


def wrap(s):
    return s if re.fullmatch(r"[\w.']+|\(.*\)", s) and balanced(s) else f"({s})"


def balanced(s):
    depth = 0
    for i, ch in enumerate(s):
        depth += ch == "("
        depth -= ch == ")"
        if depth == 0 and i < len(s) - 1 and s[0] == "(":
            return False
    return depth == 0


def render(x):
    if isinstance(x, str):
        return x
    k = x[0]
    if k == "lit":
        return "true" if x[1] else "false"
    if k == "atom":
        return x[1]
    if k == "not":
        return f"!{wrap(render(x[1]))}"
    if k == "and":
        return f"({render_chain(x, 'and', ' && ')})"
    if k == "or":
        return f"({render_chain(x, 'or', ' || ')})"
    if k == "ite":
        return f"(if {render(x[1])} then {render(x[2])} else {render(x[3])})"
    if k == "app":
        if x[1] == "okOr":
            return f"(if {render(x[2])} then .ok () else .error {x[3]})"
        raise Unsupported(f"record-check: render {x[1]}")
    raise Unsupported(f"record-check: render {x}")


def render_chain(x, kind, sep):
    out = []
    while isinstance(x, tuple) and x[0] == kind:
        out.append(render(x[1]) if not (isinstance(x[1], tuple) and x[1][0] == kind) else f"({render_chain(x[1], kind, sep)})")
        x = x[2]
    out.append(render(x))
    return sep.join(out)


# ---------------------------------------------------------------------------
# Values

class V:
    __slots__ = ("e", "t")

    def __init__(self, e, t):
        self.e, self.t = e, t

    def __repr__(self):
        return f"V({self.e!r}, {self.t!r})"


class Closure:
    """A closure value: its item and the values of its captures, in capture order."""

    def __init__(self, token, caps):
        self.token, self.caps = token, caps

    def leaves(self):
        out = []
        for name, v in self.caps:
            if isinstance(v.e, Closure):
                out.extend(v.e.leaves())
            else:
                out.append((name, v))
        return out


# Closures of `check_consistency`, by index path, with their Lean names.
CLOSURES = {
    "{closure#0}": "prepareQcHere",
    "{closure#1}": "tcHere",
    "{closure#2}": "parentOk",
    "{closure#3}": "alternateOk",
    "{closure#3}::{closure#0}": "alternateLatest",
    "{closure#3}::{closure#0}::{closure#0}": "alternateHigh",
    "{closure#3}::{closure#0}::{closure#0}::{closure#0}": "alternateDifferent",
    "{closure#4}": "timeoutOk",
    "{closure#4}::{closure#0}": "timeoutQcOk",
    "{closure#5}": "proposalOk",
    "{closure#5}::{closure#0}": "exclusionQcOk",
    "{closure#5}::{closure#1}": "justifyQcOk",
}
PROMOTED = {"{closure#0}": ".prepare", "{closure#2}": ".commit"}
LEAN_TYPE = {"Rec": "SafetyRecord", "Qc": "CompiledVerifierProgram.Qc", "Tc": "CompiledTcVerifierProgram.TimeoutCert", "RTimeout": "RecordedTimeout",
             "RProposal": "RecordedProposal"}


class Library:
    def __init__(self, mir):
        self.mir = mir
        self.layout = {k: {i: n for i, n in enumerate(v)} for k, v in LAYOUT_EXPECTED.items()}
        check_layouts(mir)
        self.main = checked_graph(item(mir, impl_header(SAFETY, "check_consistency",
                                                        "(_1: &SafetyRecord) -> std::result::Result<(), safety::RecordError>")))
        self.decode_text = item(mir, impl_header(SAFETY, "decode",
                                                 "(_1: &dyn crypto::Crypto, _2: &[u8]) -> std::result::Result<SafetyRecord, safety::RecordError>"))
        self.decode = checked_graph(self.decode_text)
        self.closure_items, self.closure_args = {}, {}
        pattern = (r"^fn [\w:]*<impl at " + re.escape(SAFETY) + r":\d+:\d+: \d+:\d+>::check_consistency::"
                   r"((?:\{closure#\d+\})(?:::\{closure#\d+\})*)\(_1: (?:&)?(\{closure@[^}]+\}), _2: (&\w+)\) -> bool \{$")
        for m in re.finditer(pattern, mir, re.M):
            require(m[2] not in self.closure_items, m[2])
            end = mir.find("\n}", m.end())
            text = mir[m.start():end + 2]
            require(m[1] in CLOSURES, f"new closure {m[1]}")
            arg = re.search(r"^    debug (\w+) => _2;$", text, re.M)
            require(arg and m[3] in ARG_TAG, f"closure argument of {m[1]}")
            self.closure_items[m[2]] = (m[1], checked_graph(text), arg[1], ARG_TAG[m[3]])
        require(sorted(v[0] for v in self.closure_items.values()) == sorted(CLOSURES),
                f"closure set changed: {sorted(v[0] for v in self.closure_items.values())}")
        for path, kind in PROMOTED.items():
            text = item(mir, impl_header(SAFETY, f"check_consistency::{path}::promoted[0]", "")
                        .replace("fn ", "const ", 1) + r": &VoteKind =")
            want = {".prepare": "Prepare", ".commit": "Commit"}[kind]
            require(re.sub(r"\s+", " ", text).endswith(f"bb0: {{ _1 = VoteKind::{want}; _0 = &_1; return; }} }}"), text)
        self.defs = {}
        self.visited = {}

    def audit(self, name, graph):
        for pc in set(graph) - self.visited.get(name, set()):
            require(graph[pc] == ["unreachable;"], f"uninterpreted block {name} {pc}: {graph[pc]}")


class Walk:
    """Lower one pure MIR function to a Lean term along its normal control flow, as a tree."""

    def __init__(self, lib, name, graph, env):
        self.lib, self.name, self.graph, self.env0 = lib, name, graph, env
        lib.visited.setdefault(name, set())
        self.counter = [0]

    def fresh(self, base):
        self.counter[0] += 1
        return f"{base}{self.counter[0]}"

    def lower(self, start="bb0", env=None):
        return self.block(start, dict(env if env is not None else self.env0), frozenset())

    # -- places and operands ----------------------------------------------
    def place(self, s, env):
        s = s.strip()
        if re.fullmatch(r"_\d+", s):
            require(s in env, f"{self.name}: unassigned {s}")
            return env[s]
        if m := re.fullmatch(r"\(\*(.+)\)", s):
            return self.place(m[1], env)
        if (m := re.fullmatch(r"\(\((.+) as Some\)\.0: (.+)\)", s)) and parens(m[1]):
            key = ("bind", self.render_key(self.place(m[1], env)))
            require(key in env, f"{self.name}: variant read outside its arm: {s}")
            return env[key]
        if (m := re.fullmatch(r"\(\((.+) as (Continue|Break)\)\.0: (.+)\)", s)) and parens(m[1]):
            key = ("bind", self.render_key(self.place(m[1], env)), m[2])
            require(key in env, f"{self.name}: {m[2]} read outside its arm: {s}")
            return env[key]
        if (m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", s)) and parens(m[1]):
            return self.field(self.place(m[1], env), int(m[2]), m[3])
        raise Unsupported(f"{self.name}: unknown place {s}")

    def render_key(self, v):
        return repr(v.e) if not isinstance(v.e, str) else v.e

    def field(self, v, n, rust_type):
        if v.t == "env":
            require(n < len(v.e.caps), (v, n))
            cap = v.e.caps[n][1]
            want = rust_type.removeprefix("&")
            if isinstance(cap.e, Closure):
                require(want.startswith("{closure@") and want == cap.e.token, f"{self.name}: capture {n}: {rust_type}")
            else:
                require(RUST_REF_TAG.get(rust_type) == cap.t, f"{self.name}: capture {n} {rust_type} is {cap.t}")
            return cap
        if v.t == "pair":
            require(n in (0, 1), (v, n))
            return v.e[n]
        require(v.t in FIELDS, f"{self.name}: field {n} of {v}")
        owner = RUST_OWNER[v.t]
        name = self.lib.layout[owner].get(n)
        require(name in FIELDS[v.t], f"{self.name}: {owner}.{name} is not read by this fragment")
        lean, tag, rust = FIELDS[v.t][name]
        require(rust_type == rust, f"{self.name}: {owner}.{name} has type {rust_type}")
        if tag == "Epoch":
            return V(tuple(f"{wrap(v.e)}.{p}" for p in lean), "Epoch")
        return V(f"{wrap(v.e)}.{lean}", tag)

    def operand(self, s, env):
        s = s.strip()
        if s in ("const true", "const false"):
            return V(T if s == "const true" else F, "Bool")
        if m := re.fullmatch(r"const (\d+)_u64", s):
            return V(m[1], "lit")
        if s == "const ()":
            return V("()", "unit")
        if m := re.fullmatch(r"const safety::SafetyRecord::check_consistency::((?:\{closure#\d+\})(?:::\{closure#\d+\})*)::promoted\[0\]", s):
            require(m[1] in PROMOTED, s)
            return V(PROMOTED[m[1]], "KindLit")
        s = re.sub(r"^(?:no_retag copy |copy |move |&mut |&)", "", s)
        return self.place(s, env)

    # -- right-hand sides --------------------------------------------------
    def rhs(self, s, env):
        if m := re.fullmatch(r"(Eq|Ne|Le|Lt|Ge|Gt)\((.+)\)", s):
            a, b = (self.operand(x, env) for x in part(m[2]))
            require(a.t in ("u64", "lit") and b.t in ("u64", "lit"), f"{self.name}: compare {a} {b}")
            sym = {"Eq": "==", "Ne": "!=", "Le": "≤", "Lt": "<", "Ge": "≥", "Gt": ">"}[m[1]]
            if m[1] in ("Eq", "Ne"):
                return V(atom(f"({wrap(a.e)} {sym} {wrap(b.e)})"), "Bool")
            return V(atom(f"(decide ({wrap(a.e)} {sym} {wrap(b.e)}))"), "Bool")
        if m := re.fullmatch(r"discriminant\((.+)\)", s):
            return V(("disc", self.operand(m[1], env)), "disc")
        if m := re.fullmatch(r"(\{closure@[^}]+\}) \{ (.+) \}", s):
            require(m[1] in self.lib.closure_items, f"{self.name}: unknown closure {m[1]}")
            caps = []
            for cap in part(m[2]):
                cname, _, val = cap.partition(": ")
                require(re.fullmatch(r"\w+", cname), cap)
                caps.append((cname, self.operand(val, env)))
            return V(Closure(m[1], caps), "closure")
        if m := re.fullmatch(r"\(((?:copy|move) _\d+),\)", s):
            return V((self.operand(m[1], env),), "tuple1")
        if m := re.fullmatch(r"\(((?:copy|move) _\d+), ((?:copy|move) _\d+)\)", s):
            return V((self.operand(m[1], env), self.operand(m[2], env)), "pair")
        if m := re.fullmatch(r"std::option::Option::<u64>::Some\((.+)\)", s):
            v = self.operand(m[1], env)
            require(v.t == "u64", v)
            return V(f"some {wrap(v.e)}", "Opt:u64")
        if s == "safety::RecordError::Inconsistent":
            return V(".inconsistent", "RecordError")
        if m := re.fullmatch(r"std::result::Result::<SafetyRecord, safety::RecordError>::Ok\(move (_\d+)\)", s):
            v = self.operand(m[1], env)
            require(v.t == "Rec", v)
            return V(f".ok {wrap(v.e)}", "Result")
        if m := re.fullmatch(r"std::result::Result::<SafetyRecord, safety::RecordError>::Err\(move (_\d+)\)", s):
            v = self.operand(m[1], env)
            require(v.t == "RecordError", v)
            return V(f".error {v.e}", "Result")
        require(not re.search(r" as \*const | as \*mut | as usize |PtrMetadata\(", s), f"{self.name}: cast {s}")
        return self.operand(s, env)

    # -- control flow ------------------------------------------------------
    def block(self, pc, env, path):
        require(pc in self.graph, f"{self.name}: missing {pc}")
        require(pc not in path, f"{self.name}: unexpected backedge to {pc}")
        path = path | {pc}
        self.lib.visited[self.name].add(pc)
        env = dict(env)
        code = self.graph[pc]
        for row in code[:-1]:
            m = re.fullmatch(r"(_\d+) = (.+);", row)
            require(m, f"{self.name} {pc}: {row}")
            env[m[1]] = self.rhs(m[2], env)
        return self.term(pc, code[-1], env, path)

    def term(self, pc, op, env, path):
        if op == "return;":
            require("_0" in env, f"{self.name}: no result")
            return env["_0"].e
        if m := re.fullmatch(r"goto -> (bb\d+);", op):
            return self.block(m[1], env, path)
        if op == "unreachable;":
            raise Unsupported(f"{self.name}: reached unreachable {pc}")
        if m := re.fullmatch(r"drop\((.+)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
            v = self.place(m[1], env)
            require(v.t in ("Codec", "Rec"), f"{self.name}: drop of {v}")
            return self.block(m[2], env, path)
        if m := re.fullmatch(r"switchInt\((?:move |copy )?(_\d+)\) -> \[(.+)\];", op):
            require(m[1] in env, f"{self.name}: switch on unassigned {m[1]}")
            return self.switch(env[m[1]], m[2], env, path)
        if m := re.fullmatch(r"(_\d+) = (.+) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", op):
            call = m[2]
            split = re.search(r"\((?=(?:move |copy |const |\)$))", call)
            require(split and call.endswith(")"), op)
            name, args = call[:split.start()], [self.operand(x, env) for x in part(call[split.end():-1])]
            env = dict(env)
            env[m[1]] = self.call(name, args)
            return self.block(m[3], env, path)
        raise Unsupported(f"{self.name} {pc}: {op}")

    def switch(self, v, arms_text, env, path):
        arms = {}
        for arm in arms_text.split(", "):
            k, _, target = arm.partition(": ")
            require(k not in arms, arms_text)
            arms[k] = target
        require("otherwise" in arms, arms_text)
        if v.t == "Bool" and v.e in (T, F):
            # A literal (a drop flag): follow the taken arm only.
            return self.block(arms.get("1" if v.e == T else "0", arms["otherwise"]), env, path)
        if v.t == "Bool":
            require(set(arms) == {"0", "otherwise"}, arms_text)
            yes = self.block(arms["otherwise"], env, path)
            no = self.block(arms["0"], env, path)
            return mk_ite(v.e, yes, no)
        require(v.t == "disc", f"{self.name}: switch on {v}")
        scrut = v.e[1]
        if scrut.t == "TryCC":
            return self.try_arms(scrut, arms, env, path)
        require(scrut.t.startswith("Opt:"), f"{self.name}: discriminant of {scrut}")
        variants = [("0", "none", None), ("1", "some", {"Tc": "tc", "u64": "prev", "Qc": "qc"}.get(scrut.t[4:], "x"))]
        out = []
        for idx, ctor, var in variants:
            target = arms.get(idx)
            require(target is not None, f"{self.name}: uncovered Option variant {idx}")
            env2 = dict(env)
            pattern = ctor
            if var:
                name = self.fresh(var)
                pattern = f"some {name}"
                env2[("bind", self.render_key(scrut))] = V(name, scrut.t[4:])
            body = render(self.block(target, env2, path))
            if var and not re.search(r"\b" + re.escape(pattern.split()[-1]) + r"\b", body):
                pattern = "some _"
            out.append(f"| {pattern} => {body}")
        require(self.graph[arms["otherwise"]] == ["unreachable;"], f"{self.name}: otherwise arm reachable")
        self.lib.visited[self.name].add(arms["otherwise"])
        return atom(f"(match {scrut.e} with " + " ".join(out) + ")")

    def try_arms(self, scrut, arms, env, path):
        require(set(arms) == {"0", "1", "otherwise"} and self.graph[arms["otherwise"]] == ["unreachable;"], arms)
        self.lib.visited[self.name].add(arms["otherwise"])
        key = self.render_key(scrut)
        ok_env = dict(env)
        ok_env[("bind", key, "Continue")] = V("()", "unit")
        err = self.fresh("e")
        err_env = dict(env)
        err_env[("bind", key, "Break")] = V(err, "Residual")
        ok = render(self.block(arms["0"], ok_env, path))
        bad = render(self.block(arms["1"], err_env, path))
        if not re.search(r"\b" + err + r"\b", bad):
            err = "_"
        return f"(match {scrut.e[1]} with | .ok () => {ok} | .error {err} => {bad})"

    # -- calls -------------------------------------------------------------
    def call(self, name, a):
        n = re.sub(r"\{closure@[^}]+\}", "{closure}", name)
        if n == "std::option::Option::<Box<TimeoutCert>>::as_deref":
            require(len(a) == 1 and a[0].t == "Opt:Tc", a)
            return a[0]
        if n == "std::option::Option::<Box<TimeoutCert>>::is_none":
            require(len(a) == 1 and a[0].t == "Opt:Tc", a)
            return V(atom(f"{wrap(a[0].e)}.isNone"), "Bool")
        if n == "TimeoutCert::permits_fresh_with":
            require([x.t for x in a] == ["Tc", "Tc"], a)
            return V(atom(f"(permitsFresh {wrap(a[0].e)} {wrap(a[1].e)})"), "Bool")
        if n == "<Hash32 as PartialEq>::ne":
            require([x.t for x in a] == ["Hash", "Hash"], a)
            return V(atom(f"({wrap(a[0].e)} != {wrap(a[1].e)})"), "Bool")
        if m := re.fullmatch(r"std::option::Option::<(\w+)>::(is_none|is_some)", n):
            require(len(a) == 1 and a[0].t == "Opt:" + OPT_INNER.get(m[1], "?"), (n, a))
            return V(atom(f"{wrap(a[0].e)}.{'isNone' if m[2] == 'is_none' else 'isSome'}"), "Bool")
        if m := re.fullmatch(r"std::option::Option::<(\w+)>::as_ref", n):
            require(len(a) == 1 and a[0].t == "Opt:" + OPT_INNER.get(m[1], "?"), (n, a))
            return a[0]
        if m := re.fullmatch(r"std::option::Option::<(&\w+)>::(is_none_or|is_some_and)::<\{closure\}>", n):
            require(len(a) == 2 and a[0].t == "Opt:" + OPT_INNER.get(m[1], "?") and a[1].t == "closure", (n, a))
            fn = self.closure_fn(a[1].e, a[0].t[4:])
            return V(atom(f"({wrap(a[0].e)}.{'all' if m[2] == 'is_none_or' else 'any'} {wrap(fn)})"), "Bool")
        if n == "types::PublicKey::is_well_formed":
            require(len(a) == 1 and a[0].t == "Key", a)
            return V(atom(f"(chk.keyWellFormed {wrap(a[0].e)})"), "Bool")
        if n == "<VoteKind as PartialEq>::eq":
            require([x.t for x in a] == ["Kind", "KindLit"], a)
            return V(atom(f"({wrap(a[0].e)} == {a[1].e})"), "Bool")
        if n == "<Hash32 as PartialEq>::eq":
            require([x.t for x in a] == ["Hash", "Hash"], a)
            return V(atom(f"({wrap(a[0].e)} == {wrap(a[1].e)})"), "Bool")
        if n == "<EpochId as PartialEq>::eq":
            require([x.t for x in a] == ["Epoch", "Epoch"], a)
            (e1, c1), (e2, c2) = a[0].e, a[1].e
            return V(atom(f"(epochEq {wrap(e1)} {wrap(c1)} {wrap(e2)} {wrap(c2)})"), "Bool")
        if n == "<std::option::Option<u64> as PartialEq>::eq":
            require([x.t for x in a] == ["Opt:u64", "Opt:u64"], a)
            return V(atom(f"({wrap(a[0].e)} == {wrap(a[1].e)})"), "Bool")
        if n == "core::num::<impl u64>::checked_sub":
            require([x.t for x in a] == ["u64", "lit"], a)
            return V(f"checkedSub {wrap(a[0].e)} {a[1].e}", "Opt:u64")
        if n in ("check_qc", "check_tc"):
            want = {"check_qc": "Qc", "check_tc": "Tc"}[n]
            require(len(a) == 1 and a[0].t == want, a)
            return V(("codec", f"(chk.{'qc' if n == 'check_qc' else 'tc'} {wrap(a[0].e)})"), "Codec")
        if n == "std::result::Result::<(), message::CodecError>::is_ok":
            require(len(a) == 1 and a[0].t == "Codec", a)
            return V(atom(a[0].e[1]), "Bool")
        if m := re.fullmatch(r"<\{closure\} as Fn<\((&\w+),\)>>::call", n):
            require(len(a) == 2 and a[0].t == "closure" and a[1].t == "tuple1", a)
            arg = a[1].e[0]
            require(arg.t == OPT_INNER.get(m[1]), (m[1], arg))
            fn = self.closure_fn(a[0].e, arg.t)
            return V(atom(f"({fn} {wrap(arg.e)})"), "Bool")
        if n == "core::bool::<impl bool>::then_some::<()>":
            require([x.t for x in a] == ["Bool", "unit"], a)
            return V(("thenSome", a[0].e), "OptUnit")
        if n == "std::option::Option::<()>::ok_or::<safety::RecordError>":
            require([x.t for x in a] == ["OptUnit", "RecordError"], a)
            return V(("app", "okOr", a[0].e[1], a[1].e), "Result")
        # The tail of `decode`.
        if n == "SafetyRecord::check_consistency":
            require(len(a) == 1 and a[0].t == "Rec", a)
            return V(f"checkConsistency chk {wrap(a[0].e)}", "CC")
        if n == "<std::result::Result<(), safety::RecordError> as Try>::branch":
            require(len(a) == 1 and a[0].t == "CC", a)
            return V(("try", a[0].e), "TryCC")
        if m := re.fullmatch(r"SafetyRecord::(prepare|proposal)_signature_verifies", n):
            require([x.t for x in a] == ["Rec", "Crypto"], a)
            return V(atom(f"({m[1]}SigOk {wrap(a[0].e)})"), "Bool")
        if n == "<std::result::Result<SafetyRecord, safety::RecordError> as FromResidual<std::result::Result<Infallible, safety::RecordError>>>::from_residual":
            require(len(a) == 1 and a[0].t == "Residual", a)
            return V(f".error {a[0].e}", "Result")
        raise Unsupported(f"{self.name}: call {name}")

    def closure_fn(self, clo, arg_tag):
        """The Lean function a closure value denotes: its definition applied to its captures."""
        path, graph, argname, tag = self.lib.closure_items[clo.token]
        require(tag == arg_tag, f"{self.name}: closure {path} applied to {arg_tag}")
        leaves = [(RENAME.get(n, n), v) for n, v in clo.leaves()]
        # The alternate closure captures both tc_here(self) and self. Share a
        # parameter only when the compiler supplied the same place both times.
        records = [i for i, (name, _) in enumerate(leaves) if name == "r"]
        if len(records) == 2:
            require(all(v.t == "Rec" and v.e == "r" for n, v in leaves if n == "r"),
                    f"conflicting record captures of {path}")
            del leaves[records[1]]
        names = [n for n, _ in leaves]
        require(len(set(names)) == len(names), f"capture names of {path}: {names}")
        lean = CLOSURES[path]
        if lean not in self.lib.defs:
            # Lower once, with the leaves as parameters.
            params = []
            for cname, v in leaves:
                require(v.t in LEAN_TYPE, f"capture {cname} of {path}: {v}")
                params.append((cname, v.t))
            env_caps = rebind(clo, {orig: V(RENAME.get(orig, orig), v.t) for orig, v in clo.leaves()})
            env = {"_1": V(env_caps, "env"), "_2": V(argname, tag)}
            body = Walk(self.lib, path, graph, env).lower()
            require(is_bool(body), f"{path}: result {body}")
            self.lib.defs[lean] = (path, params, (argname, tag), render(body))
            self.lib.audit(path, graph)
        else:
            stored = self.lib.defs[lean][1]
            require([(n, t) for n, t in stored] == [(n, v.t) for n, v in leaves], f"capture shapes of {path}")
        return " ".join([lean, "chk"] + [wrap(v.e) for _, v in leaves])


def rebind(clo, by_name):
    caps = []
    for name, v in clo.caps:
        if isinstance(v.e, Closure):
            caps.append((name, V(rebind(v.e, by_name), "closure")))
        else:
            caps.append((name, by_name[name]))
    return Closure(clo.token, caps)


def parens(s):
    depth = 0
    for ch in s:
        depth += ch == "("
        depth -= ch == ")"
        if depth < 0:
            return False
    return depth == 0


# ---------------------------------------------------------------------------
# `check_consistency`

def consistency_program(lib):
    w = Walk(lib, "check_consistency", lib.main, {"_1": V("r", "Rec")})
    body = w.lower()
    lib.audit("check_consistency", lib.main)
    require(isinstance(body, tuple) and body[0] == "app" and body[1] == "okOr" and body[3] == ".inconsistent",
            f"check_consistency result {body}")
    return render(body)


# ---------------------------------------------------------------------------
# The tail of `decode`

def normal_targets(op):
    """The normal successors of a terminator (unwind edges lead to cleanup blocks)."""
    if " -> " not in op:
        return []
    return re.findall(r"\bbb\d+\b", re.sub(r"unwind: bb\d+", "", op.rsplit(" -> ", 1)[-1]))


def check_suite_binding(lib, entry):
    """The envelope's two protocol hashes guard the normal consistency edge.

    The checksum, canonical decoding and crypto primitive remain frame
    observations. Neither the suite selector nor a failed comparison may
    bypass the guard on the way to the record check.
    """
    require(fields(lib.mir, "RecordEnvelope") == {
        "signature_suite": 0, "certified_result_contract": 1, "record": 2,
    }, "record envelope layout")
    require(fields(lib.mir, "SafetyRecord").get("key") == 2, "record key layout")
    selector = checked_graph(item(lib.mir, re.escape("fn signature_suite(_1: &types::PublicKey) -> &[u8]")))
    require(selector == {
        "bb0": ["_2 = types::PublicKey::is_mldsa(copy _1) -> [return: bb1, unwind continue];"],
        "bb1": ["switchInt(move _2) -> [0: bb3, otherwise: bb2];"],
        "bb2": ["_0 = const safety::ML_DSA_SIGNATURE_SUITE;", "goto -> bb4;"],
        "bb3": ["_0 = const safety::BLS_SIGNATURE_SUITE;", "goto -> bb4;"],
        "bb4": ["return;"],
    }, "signature suite selection")
    width = reducer.method(lib.mir, "crates/iroha_sumeragi/src/types.rs", "is_mldsa",
                           "(_1: &types::PublicKey) -> bool")
    require(checked_graph(width) == {
        "bb0": ["_3 = &((*_1).0: std::vec::Vec<u8>);",
                "_2 = std::vec::Vec::<u8>::len(move _3) -> [return: bb1, unwind continue];"],
        "bb1": ["_0 = Eq(move _2, const iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES);", "return;"],
    }, "signature suite key width")

    g = lib.decode
    region = {
        "bb20": ["_30 = move ((_25 as Continue).0: safety::RecordEnvelope);",
                 "_55 = const true;", "_24 = move _30;", "_32 = &(_24.0: types::Hash32);",
                 "_36 = &((_24.2: safety::SafetyRecord).2: types::PublicKey);",
                 "_35 = signature_suite(copy _36) -> [return: bb22, unwind: bb47];"],
        "bb22": ["_34 = <dyn crypto::Crypto as crypto::Crypto>::hash(copy _1, copy _35) -> [return: bb23, unwind: bb47];"],
        "bb23": ["_33 = &_34;", "_31 = <Hash32 as PartialEq>::ne(move _32, move _33) -> [return: bb24, unwind: bb47];"],
        "bb24": ["switchInt(move _31) -> [0: bb25, otherwise: bb28];"],
        "bb25": ["_38 = &(_24.1: types::Hash32);", "_41 = const safety::CERTIFIED_RESULT_CONTRACT;",
                 "_40 = <dyn crypto::Crypto as crypto::Crypto>::hash(copy _1, move _41) -> [return: bb26, unwind: bb47];"],
        "bb26": ["_39 = &_40;", "_37 = <Hash32 as PartialEq>::ne(move _38, move _39) -> [return: bb27, unwind: bb47];"],
        "bb27": [f"switchInt(move _37) -> [0: {entry}, otherwise: bb28];"],
        "bb28": ["_42 = safety::RecordError::WrongProtocol;",
                 "_0 = std::result::Result::<SafetyRecord, safety::RecordError>::Err(move _42);", "goto -> bb45;"],
    }
    require(all(g.get(bb) == rows for bb, rows in region.items()), "signature suite comparison")
    for block, rows in g.items():
        if block in region:
            continue
        for target in normal_targets(rows[-1]):
            require(target != entry and (target not in region or target == "bb20"),
                    f"decode bypasses suite guard from {block} to {target}")


def decode_program(lib):
    g = lib.decode
    calls = [pc for pc, code in g.items() if "SafetyRecord::check_consistency(" in code[-1]]
    require(len(calls) == 1, f"check_consistency calls in decode: {calls}")
    entry = calls[0]
    check_suite_binding(lib, entry)
    code = g[entry]
    require(len(code) == 4, f"decode {entry}: {code}")
    flag = re.fullmatch(r"(_\d+) = const false;", code[0])
    rec = re.fullmatch(r"(_\d+) = move \((_\d+)\.2: safety::SafetyRecord\);", code[1])
    ref = re.fullmatch(r"(_\d+) = &(_\d+);", code[2])
    cc = re.fullmatch(r"(_\d+) = SafetyRecord::check_consistency\(move (_\d+)\) -> \[return: (bb\d+), unwind: bb\d+\];", code[3])
    require(flag and rec and ref and cc and ref[2] == rec[1] and cc[2] == ref[1], f"decode {entry}: {code}")
    rec_local, env_local = rec[1], rec[2]
    text = "\n".join(l for c in g.values() for l in c)
    # The envelope: exactly one assignment, the `Continue` payload of the canonical decode.
    env_def = re.findall(r"^" + env_local + r" = (.+);$", text, re.M)
    require(env_def and len(env_def) == 1 and re.fullmatch(r"move (_\d+)", env_def[0]), f"envelope {env_def}")
    cont = re.findall(r"^" + env_def[0][5:] + r" = move \(\((_\d+) as Continue\)\.0: safety::RecordEnvelope\);$", text, re.M)
    require(len(cont) == 1, f"envelope payload {cont}")
    branch = re.findall(r"^" + cont[0] + r" = <std::result::Result<RecordEnvelope, safety::RecordError> as Try>::branch\(move (_\d+)\) -> ", text, re.M)
    require(len(branch) == 1, f"envelope branch {branch}")
    mapped = re.findall(r"^" + branch[0] + r" = std::result::Result::<RecordEnvelope, norito::Error>::map_err::<safety::RecordError, \{closure@[^}]+\}>\(move (_\d+), const ZeroSized: \{closure@[^}]+\}\) -> ", text, re.M)
    require(len(mapped) == 1, f"envelope map_err {mapped}")
    canon = re.findall(r"^" + mapped[0] + r" = decode_canonical::<RecordEnvelope>\(copy (_\d+)\) -> ", text, re.M)
    require(len(canon) == 1, f"canonical decode {canon}")
    require(len(re.findall(r"^" + rec_local + r" = ", text, re.M)) == 1, "record reassigned")
    # Blocks reachable from the entry without passing the call block.
    avoid, work = {"bb0"}, ["bb0"]
    while work:
        pc = work.pop()
        for t in normal_targets(g[pc][-1]):
            if t != entry and t not in avoid:
                avoid.add(t)
                work.append(t)
    require(entry not in avoid, "decode entry is the check block")
    tail, work = {entry}, [entry]
    while work:
        pc = work.pop()
        for t in normal_targets(g[pc][-1]):
            if t not in tail:
                tail.add(t)
                work.append(t)
    for pc in avoid:
        for row in g[pc]:
            if row.startswith("_0 = "):
                require(re.fullmatch(r"_0 = std::result::Result::<SafetyRecord, safety::RecordError>::Err\(move _\d+\);", row)
                        or "as FromResidual<" in row, f"decode prefix result {pc}: {row}")
                require(pc not in tail, f"decode: shared block {pc} assigns the result")
            require(not re.match(re.escape(rec_local) + r" = ", row), f"decode prefix writes the record {pc}")
            require("SafetyRecord::check_consistency(" not in row, pc)
        lib.visited.setdefault("decode", set()).add(pc)
    # The error constants of the prefix are the decode errors (never `Inconsistent`).
    errs = set()
    for pc in avoid - tail:
        for row in g[pc]:
            if m := re.fullmatch(r"_\d+ = safety::RecordError::(\w+);", row):
                errs.add(m[1])
    require(errs <= {"TooLarge", "TooShort", "Checksum", "WrongProtocol"}, f"decode prefix errors {errs}")
    env = {rec_local: V("r", "Rec"), "_1": V("crypto", "Crypto"), flag[1]: V(F, "Bool")}
    w = Walk(lib, "decode", g, env)
    # The call block's remaining statements are the record binding, already in `env`.
    body = w.term(entry, code[-1], dict(env, **{ref[1]: V("r", "Rec")}), frozenset({entry}))
    lib.visited["decode"].add(entry)
    lib.audit("decode", g)
    return render(body) if not isinstance(body, str) else body




# ---------------------------------------------------------------------------
# Inventory of record producers

CALLEES = {
    "SafetyRecord::decode": ("read_record",),
    # The predecessor decoder checks a converted record. The reverse handoff
    # reads a current record. Neither path installs a LocalKey.restore slot.
    "SafetyRecord::check_consistency": ("record_round_certificates_verify", "predecessor::decode", "decode"),
    "read_record": ("restore", "give_back"),
    "recommit_candidate": ("restore",),
    "check_recommit": ("restore",),
    "round::<impl Core>::take_restore": ("enter_height",),
    "restart::<impl Core>::restore_round": ("enter_height",),
}
WRITERS = {
    "local_keys": ["construct LocalKey"],
    "blank": ["construct Core"],
    "restore": ["loan Core.keys", "write LocalKey.restore"],
    "take_restore": ["loan Core.keys", "loan LocalKey.restore", "write LocalKey.restore"],
    "check_anchoring": ["loan Core.keys"],
}


def functions(mir):
    for m in re.finditer(r"^fn .*$", mir, re.M):
        name, params, _ = reducer.function_header(m[0])
        end = mir.find("\n}", m.end())
        require(end > 0, name[:60])
        yield name, params, mir[m.start():end + 2]


def short(name):
    m = re.fullmatch(r"[\w:]*<impl at crates/iroha_sumeragi/src/[^>]+>::(.+)", name)
    return m[1] if m else name


def mention(token):
    return re.compile(r"(?<![\w])" + re.escape(token) + r"(?![\w])(?!::\{closure#|::promoted\[)")


def callers(mir):
    """Every reference must be a call from a reviewed site with the expected multiplicity.
    Function values, fn pointers and other uses fail."""
    found = {}
    bodies = list(functions(mir))
    for callee, owners in CALLEES.items():
        token = callee if callee.startswith("SafetyRecord::") else callee.split("::")[-1]
        pattern = mention(token)
        call = re.compile(r"^_\d+ = " + re.escape(callee) + r"\((?:copy |move )[^()]*\) -> \[return: bb\d+, unwind(?:: bb\d+| continue)\];$")
        sites = []
        for full, _, body in bodies:
            for line in body.splitlines():
                if line.startswith("        ") and pattern.search(line):
                    require(call.match(line.strip()), f"non-call use of {callee}: {line.strip()}")
                    sites.append(short(full))
        total = sum(1 for line in mir.splitlines() if line.startswith("        ") and pattern.search(line))
        require(total == len(sites), f"mentions of {callee} outside functions: {total} vs {len(sites)}")
        require(tuple(sites) == owners, f"callers of {callee}: {sites}")
        found[callee] = sites
    return found


def writers(mir):
    out = {}
    for full, params, body in functions(mir):
        locals_ = {}
        for m in re.finditer(r"(_\d+): ([^,]+(?:<[^>]*>)?)", params):
            locals_[m[1]] = m[2]
        for m in re.finditer(r"^ +let (?:mut )?(_\d+): (.+);$", body, re.M):
            locals_[m[1]] = m[2]

        def local_key(base):
            b = re.fullmatch(r"\(\*(_\d+)\)", base)
            return bool(b) and re.fullmatch(r"&mut machine::LocalKey", locals_.get(b[1], "")) is not None

        effects = set()
        for line in body.splitlines():
            st = line.strip()
            if not re.match(r"(?:_\d+ = |\(|drop\()", st):
                continue
            require(not re.search(r"&raw mut |as \*mut ", st), f"raw mutable pointer in {short(full)}")
            for m in re.finditer(r"&mut \((\(\*_\d+\))\.4: std::option::Option<safety::SafetyRecord>\)", st):
                if local_key(m[1]):
                    effects.add("loan LocalKey.restore")
            for m in re.finditer(r"&mut (\(\*(_\d+)\))(?![.\w])", st):
                if locals_.get(m[2], "") == "&mut machine::LocalKey":
                    effects.add("loan LocalKey")
            if m := re.match(r"(?:drop\()?\((\(\*_\d+\))\.4: std::option::Option<safety::SafetyRecord>\)(?: = |\) -> )", st):
                if local_key(m[1]):
                    effects.add("write LocalKey.restore")
            if m := re.match(r"\(\*(_\d+)\) = ", st):
                if locals_.get(m[1], "") == "&mut machine::LocalKey":
                    effects.add("write LocalKey")
            if re.search(r"\(\(\*_\d+\)\.6: std::vec::Vec<machine::LocalKey>\)", st):
                if re.search(r"&mut \(\(\*_\d+\)\.6: std::vec::Vec<machine::LocalKey>\)", st) or re.match(
                        r"(?:drop\()?\(\(\*_\d+\)\.6: std::vec::Vec<machine::LocalKey>\)(?: = |\) -> )", st):
                    effects.add("loan Core.keys")
            if re.search(r"= machine::LocalKey \{", st):
                effects.add("construct LocalKey")
            if re.search(r"= (?:machine::)?Core \{", st):
                effects.add("construct Core")
        if effects:
            name = short(full)
            require(name not in out, f"duplicate writer {name}")
            out[name] = sorted(effects)
    require(out == WRITERS, f"LocalKey.restore / Core.keys writers changed: {out}")
    return out


def pinned_sites(mir):
    """The values written at the reviewed `LocalKey.restore` sites and the `Core.keys` source."""
    restore = item(mir, impl_header("crates/iroha_sumeragi/src/machine/restart.rs", "restore",
                                    "(_1: &mut Core, _2: &[RecordState]) -> ()"))
    stores = re.findall(r"^        \(\(\*(_\d+)\)\.4: std::option::Option<safety::SafetyRecord>\) = move (_\d+);$", restore, re.M)
    require(stores and all(s == stores[0] for s in stores), f"restore stores {stores}")
    value = stores[0][1]
    cloned = re.findall(r"^        " + value + r" = std::option::Option::<&SafetyRecord>::cloned\(move (_\d+)\) -> ", restore, re.M)
    require(len(cloned) == 1, f"restore value {cloned}")
    plan = re.findall(r"^        " + cloned[0] + r" = RestartPlan::record\(move (_\d+)\) -> ", restore, re.M)
    require(len(plan) == 1, f"restore plan record {plan}")
    take = item(mir, impl_header("crates/iroha_sumeragi/src/machine/round.rs", "take_restore",
                                 "(_1: &mut Core) -> std::option::Option<SafetyRecord>"))
    stores = re.findall(r"^        \(\(\*(_\d+)\)\.4: std::option::Option<safety::SafetyRecord>\) = move (_\d+);$", take, re.M)
    require(stores and all(s == stores[0] for s in stores), f"take_restore stores {stores}")
    none = re.findall(r"^        " + stores[0][1] + r" = (.+);$", take, re.M)
    require(none == ["std::option::Option::<SafetyRecord>::None"], f"take_restore value {none}")
    loans = re.findall(r"^        (_\d+) = &mut \(\(\*_\d+\)\.4: std::option::Option<safety::SafetyRecord>\);$", take, re.M)
    require(len(loans) == 1, f"take_restore loans {loans}")
    taken = re.findall(r"^        _0 = (std::option::Option::<SafetyRecord>::take_if::<\{closure@[^}]+\}>\(move "
                       + loans[0] + r", move _\d+\) -> \[return: bb\d+, unwind: bb\d+\]);$", take, re.M)
    require(len(taken) == 1, f"take_restore take_if {taken}")
    allowed = {taken[0], "std::option::Option::<SafetyRecord>::None"}
    for r in re.findall(r"^        _0 = (.+);$", take, re.M):
        require(r in allowed or re.fullmatch(
            r"<std::option::Option<SafetyRecord> as FromResidual<std::option::Option<Infallible>>>::from_residual"
            r"\(const std::option::Option::<Infallible>::None\) -> \[return: bb\d+, unwind: bb\d+\]", r),
            f"take_restore result {r}")
    enter = item(mir, impl_header("crates/iroha_sumeragi/src/machine/round.rs", "enter_height",
                                  "(_1: &mut Core, _2: u64, _3: bool) -> ()"))
    call = re.findall(r"^        _0 = restart::<impl Core>::restore_round\(copy _1, (?:copy|move) (_\d+)\) -> ", enter, re.M)
    require(len(call) == 1, f"enter_height restore_round {call}")
    arg = re.findall(r"^        " + call[0] + r" = (.+);$", enter, re.M)
    payload = len(arg) == 1 and re.fullmatch(r"move \(\((_\d+) as Some\)\.0: safety::SafetyRecord\)", arg[0])
    require(payload, f"enter_height record {arg}")
    taken = re.findall(r"^        " + payload[1] + r" = (.+);$", enter, re.M)
    require(len(taken) == 1 and re.fullmatch(r"round::<impl Core>::take_restore\(copy _1\) -> \[return: bb\d+, unwind: bb\d+\]", taken[0]),
            f"enter_height take_restore {taken}")
    keys = item(mir, re.escape("fn local_keys(_1: &Init, _2: std::vec::Vec<Arc<dyn Signer>>) -> "
                               "std::result::Result<(std::vec::Vec<machine::LocalKey>, std::vec::Vec<RecordState>), ConfigError>"))
    agg = re.findall(r"= machine::LocalKey \{ .*restore: move (_\d+) \};$", keys, re.M)
    require(len(agg) == 1, f"local_keys aggregate {agg}")
    none = re.findall(r"^        " + agg[0] + r" = (.+);$", keys, re.M)
    require(none == ["std::option::Option::<SafetyRecord>::None"], f"local_keys restore {none}")
    blank = item(mir, impl_header("crates/iroha_sumeragi/src/machine/restart.rs", "blank",
                                  "(_1: LocalParams, _2: Init, _3: std::vec::Vec<machine::LocalKey>, _4: (Box<dyn crypto::Crypto>, AllocationBudget), _5: u64, _6: BTreeMap<u64, ConfigSlot>, _7: HeightConfig) -> Core"))
    moved = re.findall(r"= Core \{ [^\n]*\bkeys: move (_\d+),", blank)
    require(len(moved) == 1, f"Core::blank keys {moved}")
    source = re.findall(r"^        " + moved[0] + r" = (.+);$", blank, re.M)
    require(source == ["move _3"], f"Core::blank keys source {source}")
    return True


# ---------------------------------------------------------------------------
# Lean output

PREAMBLE = """import Sumeragi.CompiledTcVerifierProgram

/-! Generated by `scripts/formal/sumeragi_record_check_mir.py` from the reducer's
dev-profile MIR. Do not edit.

`SafetyRecord::check_consistency` (`crates/iroha_sumeragi/src/safety.rs`) with its twelve
closures, and the tail of `SafetyRecord::decode` from the `check_consistency` call on the
envelope's record. Certificates are the compiled verifiers' `Qc` and `TimeoutCert`.

Observations: `Checks` (`PublicKey::is_well_formed`, `message::check_qc(..).is_ok()`,
`message::check_tc(..).is_ok()`), `frame` (`decode` up to the envelope's record: size,
checksum, canonical decode, protocol identities) and the two record signature checks.
Trusted: derived `PartialEq` of `VoteKind`, `Hash32`, `EpochId` and `Option<u64>` is
equality of the modelled fields; `Option::is_none_or` is `Option.all`. -/
namespace Sumeragi.CompiledRecordCheck
open CompiledVerifierProgram (epochEq)

/-- `RecordedProposal { view, block_hash, justify, exclusion }`. -/
structure RecordedProposal where
  view : UInt64
  blockHash : VotePreimage.Hash32
  justify : Option CompiledTcVerifierProgram.TimeoutCert
  exclusion : Option CompiledTcVerifierProgram.TimeoutCert
  deriving DecidableEq

/-- `RecordedVote { view, block_hash, result }`. -/
structure RecordedVote where
  view : UInt64
  blockHash : VotePreimage.Hash32
  result : VotePreimage.Hash32
  deriving DecidableEq

/-- `RecordedTimeout { view, high_pqc }`. -/
structure RecordedTimeout where
  view : UInt64
  highPqc : Option CompiledVerifierProgram.Qc
  deriving DecidableEq

/-- `SafetyRecord`, every field in Rust order; `EpochId` is `(epoch, epochContext)`, public
keys and signatures are their identities. -/
structure SafetyRecord where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  key : Nat
  height : UInt64
  parentCommitQc : Option CompiledVerifierProgram.Qc
  proposal : Option RecordedProposal
  proposalSignature : Option Nat
  prepare : Option RecordedVote
  prepareSignature : Option Nat
  timeout : Option RecordedTimeout
  lock : Option CompiledVerifierProgram.Qc
  highTc : Option CompiledTcVerifierProgram.TimeoutCert
  alternateTc : Option CompiledTcVerifierProgram.TimeoutCert
  firstPrepare : Option (RecordedVote × Nat)
  deriving DecidableEq

/-- `RecordError`. -/
inductive RecordError where
  | encode | tooShort | tooLarge | checksum | decode | wrongProtocol | inconsistent | wrongInstance | wrongKey
  deriving DecidableEq, Repr

/-- The checks `check_consistency` calls and this projection keeps opaque. -/
structure Checks where
  /-- `PublicKey::is_well_formed`. -/
  keyWellFormed : Nat → Bool
  /-- `message::check_qc(qc).is_ok()`. -/
  qc : CompiledVerifierProgram.Qc → Bool
  /-- `message::check_tc(tc).is_ok()`. -/
  tc : CompiledTcVerifierProgram.TimeoutCert → Bool

/-- `u64::checked_sub`. -/
def checkedSub (a b : UInt64) : Option UInt64 := if a < b then none else some (a - b)
"""

ORDER = ["prepareQcHere", "tcHere", "parentOk", "alternateDifferent", "alternateHigh", "alternateLatest",
         "alternateOk", "timeoutQcOk", "timeoutOk", "exclusionQcOk", "justifyQcOk", "proposalOk"]


def lean_inventory(found_callers, found_writers):
    rows = ", ".join(f'("{short(c)}", "{s}")' for c, sites in found_callers.items() for s in sites)
    wrows = ", ".join(f'("{k}", [{", ".join(chr(34) + e + chr(34) for e in v)}])' for k, v in sorted(found_writers.items()))
    return (
        "/-- Every call of the functions a restored record passes through, as `(callee, caller)`\n"
        "(the whole reducer MIR; any other call or mention fails the translator). -/\n"
        f"def recordCalls : List (String × String) :=\n  [{rows}]\n\n"
        "/-- Every function that writes, drops or mutably borrows `LocalKey.restore`, mutably borrows\n"
        "or replaces `Core.keys`, or builds a `LocalKey` or `Core` aggregate. The values are pinned:\n"
        "`restore` stores `RestartPlan::record(..).cloned()`, `take_restore` stores `None` and returns\n"
        "`take_if` of the slot, `local_keys` builds `restore: None`, `Core::blank` moves its key list in,\n"
        "and `enter_height` passes `restore_round` the `Some` payload of `take_restore()`. -/\n"
        f"def restoreWriters : List (String × List String) :=\n  [{wrows}]\n")


def generate(mir):
    lib = Library(mir)
    main = consistency_program(lib)
    tail = decode_program(lib)
    found_callers = callers(mir)
    found_writers = writers(mir)
    pinned_sites(mir)
    require(sorted(lib.defs) == sorted(ORDER), f"closure definitions {sorted(lib.defs)}")
    # Use the same checked operands as the receive path on full verifier fields.
    actual, ops = justify.extracted(mir)
    for key in ("permits", "permitsHigh", "permitsDifferent"):
        require(actual[key] == justify.JUSTIFY_EXPECTED[key], f"altered witness predicate {key}")
    lower, upper, other = (justify.common.LEAN_OPS[ops[k]] for k in ("lower", "upper", "other"))
    out = [PREAMBLE, f"""/-- `TimeoutCert::permits_fresh_with`, over the original certificate fields. -/
def permitsFresh (tc w : CompiledTcVerifierProgram.TimeoutCert) : Bool :=
  tc.instanceId == w.instanceId && epochEq tc.epoch tc.epochContext w.epoch w.epochContext &&
    tc.height == w.height && decide (w.view {upper} tc.view) && tc.highPqc.any (fun q =>
      decide (q.fields.view {lower} w.view) &&
      w.highPqc.all (fun a => a.fields.blockHash {other} q.fields.blockHash))
"""]
    for name in ORDER:
        path, params, (arg, tag), body = lib.defs[name]
        ps = " ".join(f"({n} : {LEAN_TYPE[t]})" for n, t in params)
        own = "chk" if re.search(r"\bchk\b", body) else "_chk"
        out.append(f"/-- `check_consistency::{path}`. -/\n"
                   f"def {name} ({own} : Checks) {ps} ({arg} : {LEAN_TYPE[tag]}) : Bool :=\n  {body}\n")
    out.append("/-- `SafetyRecord::check_consistency`. -/\n"
               "def checkConsistency (chk : Checks) (r : SafetyRecord) : Except RecordError Unit :=\n"
               f"  {main}\n")
    out.append("/-- `SafetyRecord::decode(crypto, bytes)`: `frame` is everything before the\n"
               "`check_consistency` call on the envelope's record. -/\n"
               "def decode {β : Type} (chk : Checks) (frame : β → Except RecordError SafetyRecord)\n"
               "    (prepareSigOk proposalSigOk : SafetyRecord → Bool) (bytes : β) : Except RecordError SafetyRecord :=\n"
               f"  match frame bytes with\n  | .error e => .error e\n  | .ok r => {tail}\n")
    out.append(lean_inventory(found_callers, found_writers))
    out.append("end Sumeragi.CompiledRecordCheck\n")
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
