#!/usr/bin/env python3
"""Compile the reducer's view invariant inputs from the pinned rustc MIR.

The signing trace (`CompiledSigningTrace`) assumes, at a fresh Timeout for view
`w`, that the live lock's view is at most `w` (`Seg.timeout`'s `bounded`). In
the reducer this is the invariant `high_pqc.view <= Core.view` together with
`sign_timeout(w)` being called with `w >= Core.view`. This translator reads,
from the unoptimized dev-profile MIR of `iroha_sumeragi`:

* the inventory of every statement that assigns or mutably borrows
  `Core.view`, `Core.high_pqc` or `Core.awaiting` (exactly `advance_to`,
  `enter_height`, `restore_round`; `on_qc`, `enter_height`, `restore_round`;
  `commit_height`, `enter_height`);
* the callers of `advance_to` (exactly `sign_timeout`, `on_qc`,
  `on_verified_tc`) and every call site of `sign_timeout` with the argument it
  passes: a fresh read of `Core.view` in the calling block, or a local whose
  comparison with a fresh read of `Core.view` guards the call;
* the view write of `advance_to` (bb0-bb2), the advance test that follows the
  lock step of `on_qc` (bb37-bb42), and the advance of `on_verified_tc` (its
  `checked_add` overflow exit, bb0-bb3, and from its `on_qc(tc.high_pqc, Tc)` call,
  bb29-bb44), with their comparisons;
* the windows in which the invariant can be broken (between the lock store and
  the advance): every `Core` call in them reaches no `sign_timeout`, no writer
  of the view, the lock or `awaiting`, and no `on_qc`/`on_verified_tc`;
* the fresh-entry writes of the signer state that `CompiledEnter` does not
  project: `select_keys`' write of `Core.safety` and `SafetyRecord::fresh`, and
  the frame of `enter_height`'s other callees before its final `propose`.

The comparisons are emitted into `CompiledViewInvariantProgram.lean`; a changed
comparison changes the generated text. Every other instruction of a listed block
must match its reviewed template, an unlisted call site, writer or caller fails
with `Unsupported`. Debug-scope and storage markers are skipped; cleanup blocks
and unwind edges are not interpreted. The checks of `sumeragi_signing_trace_mir.py`
(the frame of `Core::handle`, `Mine::default`, the `on_qc` lock prefix) are run
first and are part of this gate.
"""
from __future__ import annotations

from functools import lru_cache
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_signing_mir as signing  # noqa: E402
import sumeragi_signing_trace_mir as trace  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledViewInvariantProgram.lean"
MACHINE = "crates/iroha_sumeragi/src/machine/"


def require(test, detail):
    if not test:
        raise Unsupported(f"view invariant MIR: {detail}")


# ---------------------------------------------------------------------------
# Layouts

LAYOUT = {
    "Core": {"awaiting": 19, "height": 20, "view": 21, "safety": 32, "timeout_view": 33,
             "mine": 40, "high_pqc": 56, "high_tc": 57, "alternate_tc": 58},
    "Qc": {"view": 4, "block_hash": 5},
    "SafetyRecord": {"alternate_tc": 12, "first_prepare": 13},
    "TimeoutCert": {"view": 3, "high_pqc": 6},
    "Mine": {"prepare": 1, "commit": 2, "timeout": 3},
}


def _layouts(mir):
    for typ, used in LAYOUT.items():
        aggregate = {"Mine": "Mine", "TimeoutCert": "TimeoutCert"}.get(typ, typ)
        actual = signing.fields(mir, aggregate)
        require(all(actual.get(k) == v for k, v in used.items()), f"{typ} layout")


# ---------------------------------------------------------------------------
# Writer inventory of the view, the lock and the awaiting flag

TRACKED = {"view", "high_pqc", "awaiting"}

# Every function that assigns or mutably borrows a tracked field, with the exact effects.
WRITERS = {
    "advance_to": {"write Core.view"},
    "enter_height": {"write Core.view", "write Core.high_pqc", "write Core.awaiting"},
    "restore_round": {"write Core.view", "loan Core.high_pqc"},
    "on_qc": {"write Core.high_pqc"},
    "commit_height": {"write Core.awaiting"},
}

_NONASSIGN = re.compile(r"(?:return|resume|unreachable|ConstEvalCounter|goto -> bb\d+|"
                        r"(?:StorageLive|StorageDead)\(_\d+\)|(?:switchInt|assert|drop)\(.+\) -> .+);")


def _short(name):
    m = re.fullmatch(r"[\w:]*<impl at crates/iroha_sumeragi/src/[^>]+>::(.+)", name)
    return m[1] if m else name


@lru_cache(maxsize=2)
def inventory(mir):
    """Every direct write and mutable loan of a tracked `Core` field, by function."""
    layout = signing.fields(mir, "Core")
    layouts = {"Core": {i: f for f, i in layout.items() if f in TRACKED}}
    found = {}
    lines = iter(mir.splitlines())
    for header in lines:
        if not header.startswith("fn "):
            continue
        owner, params, result = reader.function_header(header)
        locals_ = {"_0": signing._writer_type(result)}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", params):
            locals_[m[1]] = signing._writer_type(m[2])
        in_block = False
        effects = set()
        for line in lines:
            if line == "}":
                break
            if m := re.fullmatch(r" +let (?:mut )?(_\d+): (.+);", line):
                locals_[m[1]] = signing._writer_type(m[2])
                continue
            if re.fullmatch(r"    bb\d+(?: \(cleanup\))?: \{", line):
                in_block = True
                continue
            if line == "    }":
                in_block = False
            if not in_block:
                continue
            st = line.strip()
            if " = " not in st:
                require(_NONASSIGN.fullmatch(st), f"unknown instruction {st}")
                continue
            dst, rhs = st.removesuffix(";").split(" = ", 1)
            rhs = rhs.split(" -> ", 1)[0]
            if not re.fullmatch(r"_\d+", dst):
                _, touched = signing._writer_place(dst, locals_, layouts)
                effects.update("write " + f for f in touched)
            if borrow := re.fullmatch(r"&(?:raw )?mut (.+)", rhs):
                _, loaned = signing._writer_place(borrow[1], locals_, layouts)
                effects.update("loan " + f for f in loaned)
            require(not re.search(r"\bas \*mut\b", rhs), f"raw mutable pointer in {_short(owner)}")
        else:
            raise Unsupported(f"view invariant MIR: unterminated {header[:80]}")
        if effects:
            short = _short(owner)
            require(short not in found, f"duplicate writer {short}")
            found[short] = effects
    return found


# ---------------------------------------------------------------------------
# Core call graph (all machine methods and their closures)

CORE_METHOD = trace.CORE_METHOD


@lru_cache(maxsize=2)
def graph(mir):
    """Map each `Core` method and owned closure to (locals, blocks, Core callees and closures)."""
    core, closures, items = {}, {}, {}
    machine = [f for f in trace._functions(mir) if MACHINE in f[0] and "<impl at" in f[0]]
    # An impl block is a `Core` impl if one of its methods takes `&Core`/`&mut Core`; every
    # function of such a block (methods and associated functions) is a `Core` item.
    impls = {name.split(">::", 1)[0] for name, params, ret, body in machine
             if re.match(r"_1: &(?:mut )?Core(?:,|$)", params)}
    for name, params, ret, body in machine:
        tail = trace._short(name)
        if "::{closure#" not in tail and name.split(">::", 1)[0] in impls:
            require(tail not in core, f"duplicate Core method {tail}")
            core[tail] = name
    for name, params, ret, body in machine:
        tail = trace._short(name)
        if "::{closure#" in tail:
            if core.get(tail.split("::{closure#", 1)[0]) != name.split("::{closure#", 1)[0]:
                continue
            cid = re.match(r"_1: (?:&(?:mut )?)?(\{closure@[^}]+\})", params)
            require(cid and cid[1] not in closures, f"closure identity {tail}")
            closures[cid[1]] = tail
        elif core.get(tail) != name:
            continue
        require(tail not in items, f"duplicate item {tail}")
        items[tail] = (params, ret, body)
    info = {}
    for tail, (params, ret, body) in items.items():
        locals_ = {"_0": signing._writer_type(ret)}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", params):
            locals_[m[1]] = signing._writer_type(m[2])
        declared, blocks = trace._graph(tail, body)
        locals_ = {**locals_, **declared}
        callees = {closure for cid, closure in closures.items() if cid in body and closure != tail}
        for clean, rows in blocks.values():
            for row in rows:
                call = trace._call(row)
                if call is None:
                    continue
                callee, args = call
                if m := CORE_METHOD.fullmatch(callee):
                    require(m[1] in core, f"unresolved Core method {callee} in {tail}")
                    callees.add(m[1])
                    continue
                for token in re.findall(r"_\d+", args):
                    require(not re.search(r"\bCore\b", locals_.get(token, "")),
                            f"Core reference passed to {callee} in {tail}")
        info[tail] = (locals_, blocks, callees)
    return info


@lru_cache(maxsize=2)
def signer_effects(mir):
    """Direct writes and mutable loans of the signer state (`CompiledSigningTrace.Sig`) by item."""
    layouts = {}
    for typ, aggregate, selected in trace.TRACKED:
        layout = signing.fields(mir, aggregate)
        layouts[typ] = {i: f for f, i in layout.items() if selected is None or f in selected}
    out = {}
    for tail, (locals_, blocks, _) in graph(mir).items():
        found = set()
        for clean, rows in blocks.values():
            for row in rows:
                if " = " not in row:
                    continue
                dst, rhs = row.removesuffix(";").split(" = ", 1)
                rhs = rhs.split(" -> ", 1)[0]
                if not re.fullmatch(r"_\d+", dst):
                    _, touched = signing._writer_place(dst, locals_, layouts)
                    found.update("write " + x for x in touched)
                if borrow := re.fullmatch(r"&(?:raw )?mut (.+)", rhs):
                    _, loaned = signing._writer_place(borrow[1], locals_, layouts)
                    found.update("loan " + x for x in loaned if x not in {"Core.*", "LocalKey.*"})
        if found:
            out[tail] = found
    return out


def reach(mir, start):
    """Every `Core` method or closure reachable from `start` (inclusive)."""
    info = graph(mir)
    seen, todo = {start}, [start]
    while todo:
        f = todo.pop()
        require(f in info, f"unknown Core item {f}")
        for g in info[f][2]:
            if g not in seen:
                seen.add(g)
                todo.append(g)
    return seen


def callers(mir, target):
    """Call sites (function, block, row) of the Core method `target`."""
    out = []
    for f, (_, blocks, _) in graph(mir).items():
        for bb, (clean, rows) in blocks.items():
            for row in rows:
                call = trace._call(row)
                if call and (m := CORE_METHOD.fullmatch(call[0])) and m[1] == target:
                    out.append((f, bb, clean, row))
    return out


# The functions whose reach makes a window unsafe: they sign a timeout, write the view,
# the lock or the awaiting flag, or run a lock step.
HAZARDS = {"sign_timeout", "advance_to", "on_qc", "on_verified_tc", "commit_height",
           "enter_height", "restore_round", "restore"}


def hazard_free(mir, f):
    hit = reach(mir, f) & HAZARDS
    require(not hit, f"{f} reaches {sorted(hit)}")


# ---------------------------------------------------------------------------
# Block templates

def _blocks(mir, name):
    info = graph(mir)
    require(name in info, f"missing {name}")
    return info[name][1]


def _match(name, blocks, template, relations=None):
    """Require each listed normal block to equal its template; return the relations read."""
    rel = {}
    for line in template.strip().splitlines():
        label, _, operations = line.partition(" ")
        bb = int(label)
        require(bb in blocks and not blocks[bb][0], f"{name} bb{bb} kind")
        expected = operations.split(" | ")
        rows = blocks[bb][1]
        require(len(rows) == len(expected), f"{name} bb{bb} instruction count")
        for row, wanted in zip(rows, expected, strict=True):
            if "REL(" in wanted:
                pattern = re.escape(wanted).replace(r"REL\(", r"(Eq|Ne|Gt|Ge|Lt|Le)\(")
                m = re.fullmatch(pattern, row)
                require(m, f"{name} bb{bb}: {row}")
                rel[bb] = m[1]
            else:
                require(row == wanted, f"{name} bb{bb}: {row}")
    return rel


ADVANCE = """
0 _5 = copy ((*_1).21: u64); | _4 = REL(copy _2, move _5); | switchInt(move _4) -> [0: bb1, otherwise: bb30];
1 _6 = copy ((*_1).19: bool); | switchInt(move _6) -> [0: bb2, otherwise: bb30];
2 ((*_1).21: u64) = copy _2; | _7 = round::<impl Core>::reset_view(copy _1) -> [return: bb3, unwind continue];
30 return;
"""

# on_qc after the lock step: the store (bb35, pinned by the signing trace) runs prune_bodies
# and joins the keep exit at bb37; bb39-bb42 decide advance_to(c.view, false).
LEARN = """
37 _71 = &((*_1).56: std::option::Option<message::Qc>); | _70 = std::option::Option::<Qc>::as_ref(move _71) -> [return: bb38, unwind: bb85];
38 _69 = &_70; | _74 = &_2; | _73 = std::option::Option::<&Qc>::Some(copy _74); | _72 = &_73; | _68 = <std::option::Option<&Qc> as PartialEq>::eq(move _69, move _72) -> [return: bb39, unwind: bb85];
39 _76 = &_3; | _77 = const machine::votes::<impl machine::Core>::on_qc::promoted[2]; | _75 = <PqcVia as PartialEq>::ne(move _76, move _77) -> [return: bb40, unwind: bb85];
40 switchInt(move _75) -> [0: bb43, otherwise: bb41];
41 _79 = copy ((*_1).21: u64); | _78 = REL(copy _27, move _79); | switchInt(move _78) -> [0: bb43, otherwise: bb42];
42 _80 = timeout::<impl Core>::advance_to(copy _1, copy _27, const false) -> [return: bb94, unwind: bb85];
43 switchInt(copy _68) -> [0: bb47, otherwise: bb44];
44 _82 = &((*_1).61: std::collections::BTreeMap<types::Hash32, availability::artifact::custody::AvailableBody>); | _83 = &_28; | _81 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _82, copy _83) -> [return: bb45, unwind: bb85];
45 switchInt(move _81) -> [0: bb46, otherwise: bb47];
46 _85 = copy ((*_1).20: u64); | _120 = const false; | _86 = move _32; | _84 = machine::sync::<impl Core>::want(copy _1, copy _28, move _85, move _86) -> [return: bb95, unwind: bb85];
47 _88 = &_3; | _89 = const machine::votes::<impl machine::Core>::on_qc::promoted[1]; | _87 = <PqcVia as PartialEq>::eq(move _88, move _89) -> [return: bb48, unwind: bb85];
48 switchInt(move _87) -> [0: bb49, otherwise: bb69];
93 goto -> bb37;
94 goto -> bb43;
95 goto -> bb47;
"""

# The first checked_add guards all effects, including witness retention. On a finite
# next view the TC update rejoins bb29 before the lock step at bb31. The high-TC
# selection and the witness update are also checked by sumeragi_verified_tc_mir.py.
VERIFIED_TC = """
0 _66 = const false; | _64 = const false; | _67 = const false; | _65 = const false; | _66 = const true; | _6 = copy (_2.3: u64); | _5 = core::num::<impl u64>::checked_add(move _6, const 1_u64) -> [return: bb1, unwind: bb60];
1 _7 = discriminant(_5); | switchInt(move _7) -> [1: bb2, 0: bb3, otherwise: bb61];
2 _4 = copy ((_5 as Some).0: u64); | _10 = &((*_1).57: std::option::Option<message::TimeoutCert>); | _9 = std::option::Option::<TimeoutCert>::as_ref(move _10) -> [return: bb4, unwind: bb60];
3 drop(_2) -> [return: bb46, unwind continue];
4 _12 = &(_2.3: u64); | _11 = {closure@crates/iroha_sumeragi/src/machine/timeout.rs:264:45: 264:48} { tc: move _12 }; | _8 = std::option::Option::<&TimeoutCert>::is_none_or::<{closure@crates/iroha_sumeragi/src/machine/timeout.rs:264:45: 264:48}>(move _9, move _11) -> [return: bb5, unwind: bb60];
5 switchInt(move _8) -> [0: bb28, otherwise: bb6];
6 _14 = &mut ((*_1).57: std::option::Option<message::TimeoutCert>); | _16 = &_2; | _15 = <TimeoutCert as Clone>::clone(move _16) -> [return: bb7, unwind: bb60];
7 _13 = std::option::Option::<TimeoutCert>::replace(move _14, move _15) -> [return: bb8, unwind: bb60];
8 _65 = const true; | _18 = &(_2.6: std::option::Option<message::Qc>); | _17 = std::option::Option::<Qc>::is_none(move _18) -> [return: bb9, unwind: bb58];
9 switchInt(move _17) -> [0: bb13, otherwise: bb10];
10 _19 = std::option::Option::<Box<TimeoutCert>>::None; | drop(((*_1).58: std::option::Option<std::boxed::Box<message::TimeoutCert>>)) -> [return: bb11, unwind: bb12];
11 ((*_1).58: std::option::Option<std::boxed::Box<message::TimeoutCert>>) = move _19; | goto -> bb26;
13 _20 = discriminant(_13); | switchInt(move _20) -> [1: bb14, 0: bb26, otherwise: bb61];
14 _65 = const false; | _64 = const true; | _21 = move ((_13 as Some).0: message::TimeoutCert); | _26 = &(_21.6: std::option::Option<message::Qc>); | _25 = std::option::Option::<Qc>::as_ref(move _26) -> [return: bb15, unwind: bb55];
15 _24 = std::option::Option::<&Qc>::map::<Hash32, {closure@crates/iroha_sumeragi/src/machine/timeout.rs:271:46: 271:49}>(move _25, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/timeout.rs:271:46: 271:49}) -> [return: bb16, unwind: bb55];
16 _23 = &_24; | _30 = &(_2.6: std::option::Option<message::Qc>); | _29 = std::option::Option::<Qc>::as_ref(move _30) -> [return: bb17, unwind: bb55];
17 _28 = std::option::Option::<&Qc>::map::<Hash32, {closure@crates/iroha_sumeragi/src/machine/timeout.rs:272:49: 272:52}>(move _29, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/timeout.rs:272:49: 272:52}) -> [return: bb18, unwind: bb55];
18 _27 = &_28; | _22 = <std::option::Option<Hash32> as PartialEq>::ne(move _23, move _27) -> [return: bb19, unwind: bb55];
19 switchInt(move _22) -> [0: bb24, otherwise: bb20];
20 _64 = const false; | _33 = move _21; | _32 = Box::<TimeoutCert>::new(move _33) -> [return: bb21, unwind: bb55];
21 _31 = std::option::Option::<Box<TimeoutCert>>::Some(move _32); | drop(((*_1).58: std::option::Option<std::boxed::Box<message::TimeoutCert>>)) -> [return: bb22, unwind: bb23];
22 ((*_1).58: std::option::Option<std::boxed::Box<message::TimeoutCert>>) = move _31; | goto -> bb24;
24 switchInt(copy _64) -> [0: bb25, otherwise: bb48];
25 _64 = const false; | goto -> bb26;
26 _68 = discriminant(_13); | switchInt(move _68) -> [1: bb49, 0: bb27, otherwise: bb61];
27 _65 = const false; | goto -> bb29;
28 _35 = &_2; | _34 = timeout::<impl Core>::remember_alternate(copy _1, copy _35) -> [return: bb62, unwind: bb60];
29 _37 = &(_2.6: std::option::Option<message::Qc>); | _36 = <std::option::Option<Qc> as Clone>::clone(move _37) -> [return: bb30, unwind: bb60];
30 _38 = discriminant(_36); | switchInt(move _38) -> [1: bb31, 0: bb32, otherwise: bb61];
31 _39 = move ((_36 as Some).0: message::Qc); | _41 = PqcVia::Tc; | _40 = votes::<impl Core>::on_qc(copy _1, copy _39, move _41) -> [return: bb63, unwind: bb60];
32 _43 = copy (_2.3: u64); | _44 = copy ((*_1).21: u64); | _42 = REL(move _43, move _44); | switchInt(move _42) -> [0: bb45, otherwise: bb33];
33 _45 = copy ((*_1).19: bool); | switchInt(move _45) -> [0: bb34, otherwise: bb45];
34 _47 = &((*_1).23: topology::Topology); | _46 = Topology::leader(move _47, copy _4) -> [return: bb35, unwind: bb60];
35 _50 = std::option::Option::<u32>::Some(copy _46); | _49 = &_50; | _53 = &(*_1); | _52 = Core::my_index(move _53) -> [return: bb36, unwind: bb60];
36 _51 = &_52; | _48 = <std::option::Option<u32> as PartialEq>::ne(move _49, move _51) -> [return: bb37, unwind: bb60];
37 switchInt(move _48) -> [0: bb44, otherwise: bb38];
38 switchInt(copy _3) -> [0: bb39, otherwise: bb44];
39 _55 = &(*_1); | _54 = Core::member_key(move _55, copy _46) -> [return: bb40, unwind: bb60];
40 _56 = discriminant(_54); | switchInt(move _56) -> [1: bb41, 0: bb44, otherwise: bb61];
41 _57 = move ((_54 as Some).0: types::PublicKey); | _67 = const true; | _59 = move _57; | _66 = const false; | _62 = move _2; | _61 = Box::<TimeoutCert>::new(move _62) -> [return: bb42, unwind: bb53];
42 _60 = WireMessage::Tc(move _61); | _67 = const false; | _58 = Core::send(copy _1, move _59, move _60) -> [return: bb43, unwind: bb53];
43 _67 = const false; | goto -> bb44;
44 _63 = timeout::<impl Core>::advance_to(copy _1, copy _4, const true) -> [return: bb64, unwind: bb60];
45 switchInt(copy _66) -> [0: bb46, otherwise: bb51];
46 return;
48 drop(_21) -> [return: bb25, unwind: bb58];
49 switchInt(copy _65) -> [0: bb27, otherwise: bb50];
50 drop(((_13 as Some).0: message::TimeoutCert)) -> [return: bb27, unwind: bb60];
51 drop(_2) -> [return: bb46, unwind continue];
61 unreachable;
62 goto -> bb29;
63 goto -> bb32;
64 goto -> bb45;
"""

# Normal blocks of on_qc's TC-route return (bb48 -> bb69 -> return; bb90 is `unreachable`).
TC_RETURN = {69, 70, 71, 72, 76, 77, 78, 79, 80, 90}


def _successors(blocks, bb):
    clean, rows = blocks[bb]
    term = rows[-1]
    if m := re.fullmatch(r"goto -> bb(\d+);", term):
        return [int(m[1])]
    return [int(t) for t in re.findall(r"(?:return|success|otherwise|\d+): bb(\d+)", term)]


def _reachable(blocks, start):
    seen, todo = {start}, [start]
    while todo:
        bb = todo.pop()
        require(bb in blocks and not blocks[bb][0], f"normal block bb{bb}")
        for t in _successors(blocks, bb):
            if t not in seen:
                seen.add(t)
                todo.append(t)
    return seen


# Core calls inside each window in which the invariant can be broken, or whose reads are
# identified with an earlier read of the view or the awaiting flag.
LOCK_PREFIX = ("verify_qc_cached", "signer_keys", "my_index", "proxy_tail_of")
LEARN_WINDOW = ("prune_bodies", "want")
TC_WINDOW = ("my_index", "member_key", "send")


@lru_cache(maxsize=2)
def windows(mir):
    """Check the lock-step windows and return the relations they decide."""
    graph_, relations, via = trace.lock_checked(mir)
    require(via.get(1) == "PqcVia.tc" and via.get(2) == "PqcVia.tc", "on_qc TC route constants")
    on_qc = _blocks(mir, "on_qc")
    learn = _match("on_qc", on_qc, LEARN)
    # The store at bb35 continues to prune_bodies and bb93; both exits of the lock step join bb37.
    require(on_qc[35][1][-1] == "_67 = Core::prune_bodies(copy _1) -> [return: bb93, unwind: bb85];",
            "on_qc store continuation")
    require(on_qc[32][1][-1] == "switchInt(move _59) -> [0: bb37, otherwise: bb33];", "on_qc keep exit")
    # Core calls from the awaiting guard (bb7) to advance_to (bb42) on every route, and to the
    # TC-route return: none reaches a hazard.
    calls = set()
    for bb in list(range(7, 43)) + [43, 44, 45, 46, 47, 48, 92, 93, 94, 95]:
        if bb in on_qc and not on_qc[bb][0]:
            for row in on_qc[bb][1]:
                call = trace._call(row)
                if call and (m := CORE_METHOD.fullmatch(call[0])):
                    calls.add(m[1])
    require(calls == {"verify_qc_cached", "signer_keys", "my_index", "proxy_tail_of", "prune_bodies",
                      "advance_to", "want"}, f"on_qc window calls {sorted(calls)}")
    for f in LOCK_PREFIX + LEARN_WINDOW:
        hazard_free(mir, f)
    # The TC route leaves at bb48 for bb69; every block it can reach before returning to
    # on_verified_tc only drops values and returns.
    tail = _reachable(on_qc, 69)
    require(tail == TC_RETURN, f"on_qc TC-route return blocks {sorted(tail)}")
    for bb in tail:
        for row in on_qc[bb][1]:
            require(trace._call(row) is None, f"on_qc TC-route return bb{bb}: {row}")

    tc = _blocks(mir, "on_verified_tc")
    require({b for b, (clean, _) in tc.items() if not clean}
            == {int(row.split(" ", 1)[0]) for row in VERIFIED_TC.strip().splitlines()},
            "on_verified_tc normal blocks")
    tc_rel = _match("on_verified_tc", tc, VERIFIED_TC)
    # The older/equal TC path may store a witness, never advance or sign.
    hazard_free(mir, "remember_alternate")
    for f in TC_WINDOW:
        hazard_free(mir, f)

    advance = _blocks(mir, "advance_to")
    adv_rel = _match("advance_to", advance, ADVANCE)
    return {"advance": adv_rel[0], "learn": learn[41], "tc": tc_rel[32],
            "lockGuard": relations}


# ---------------------------------------------------------------------------
# Routes of on_qc: the `via` argument of every call site

ROUTES = {"on_current": "wire", "on_status": "wire", "on_timeout": "timeout",
          "on_verified_tc": "tc", "try_form_qc": "formed"}


@lru_cache(maxsize=2)
def routes(mir):
    found = {}
    for f, bb, clean, row in callers(mir, "on_qc"):
        require(not clean and f not in found, f"on_qc call in {f}")
        m = re.fullmatch(r"_\d+ = votes::<impl Core>::on_qc\(copy _1, (?:move|copy) _\d+, move (_\d+)\) -> "
                         r"\[return: bb\d+, unwind(?:: bb\d+| continue)\];", row)
        require(m, f"{f}: on_qc call shape {row}")
        rows = _blocks(mir, f)[bb][1]
        via = [re.fullmatch(rf"{m[1]} = PqcVia::(\w+);", r) for r in rows[:-1]]
        via = [v[1] for v in via if v]
        require(len(via) == 1, f"{f}: on_qc route is not a constant of the call block")
        found[f] = via[0].lower()
    require(found == ROUTES, f"on_qc routes {found}")
    tc = [(f, bb) for f, (_, blocks, _) in graph(mir).items() for bb, (clean, rows) in blocks.items()
          for r in rows if re.search(r"\bPqcVia::Tc\b", r)]
    require(tc == [("on_verified_tc", 31)], f"PqcVia::Tc constructions {tc}")
    return found


# ---------------------------------------------------------------------------
# Callers of advance_to and the call sites of sign_timeout

ADVANCE_CALLERS = {"sign_timeout", "on_qc", "on_verified_tc"}

# Expected sign_timeout call sites: the argument is a fresh read of Core.view ("view") or a
# local guarded by a comparison with a fresh read of Core.view ("guarded").
SITES = {
    "check_held": ("checkHeld", "view"),
    "signed_defect": ("signedDefect", "guarded"),
    "reject_payload": ("rejectPayload", "view"),
    "timeout_insert": ("timeoutInsert", "guarded"),
    "on_tick": ("onTick", "view"),
    "rebroadcast": ("rebroadcast", "view"),
}

_VIEW_READ = "copy ((*_1).21: u64)"


def _predecessors(blocks):
    preds = {}
    for bb, (clean, rows) in blocks.items():
        if clean:
            continue
        term = rows[-1]
        normal = re.findall(r"(?:return|success|otherwise|\d+): bb(\d+)", term)
        if m := re.fullmatch(r"goto -> bb(\d+);", term):
            normal = [m[1]]
        for t in normal:
            preds.setdefault(int(t), set()).add(bb)
    return preds


def _pure_row(row, f):
    """A row on the path from a guard to its call: no Core call, no write of the view."""
    call = trace._call(row)
    if call is not None:
        callee, args = call
        require(not CORE_METHOD.fullmatch(callee), f"{f}: Core call {callee} between guard and call")
        require("_1" not in re.findall(r"_\d+", args), f"{f}: Core passed to {callee}")
    require(not row.startswith("((*_1).21: u64) ="), f"{f}: view write between guard and call")


@lru_cache(maxsize=2)
def sites(mir):
    """Classify every sign_timeout call site; return {site: (lean name, kind, relation)}."""
    adv = {f for f, *_ in callers(mir, "advance_to")}
    require(adv == ADVANCE_CALLERS and len(callers(mir, "advance_to")) == 3, f"advance_to callers {sorted(adv)}")
    found = {}
    for f, bb, clean, row in callers(mir, "sign_timeout"):
        require(not clean and f in SITES and f not in found, f"unlisted sign_timeout call in {f}")
        lean, kind = SITES[f]
        blocks = _blocks(mir, f)
        m = re.fullmatch(r"_\d+ = timeout::<impl Core>::sign_timeout\(copy _1, (?:copy|move) (_\d+)\) -> "
                         r"\[return: bb\d+, unwind(?:: bb\d+| continue)\];", row)
        require(m, f"{f}: sign_timeout call shape {row}")
        arg = m[1]
        rows = blocks[bb][1]
        assigns = [r for r in rows[:-1] if r.startswith(arg + " = ")]
        if kind == "view":
            require(assigns == [f"{arg} = {_VIEW_READ};"], f"{f}: argument is not a fresh view read")
            found[f] = (lean, kind, None)
            continue
        require(not assigns, f"{f}: guarded argument reassigned in the call block")
        for r in rows[:-1]:
            _pure_row(r, f)
        # Walk unique predecessors to the comparison of the argument with a fresh view read.
        preds = _predecessors(blocks)
        current, relation = bb, None
        for _ in range(8):
            ps = preds.get(current, set())
            require(len(ps) == 1, f"{f}: bb{current} has predecessors {sorted(ps)}")
            p = ps.pop()
            prow = blocks[p][1]
            term = prow[-1]
            guard = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: bb(\d+), otherwise: bb(\d+)\];", term)
            require(not guard or int(guard[2]) != current, f"{f}: both edges of bb{p} reach the call")
            if guard and int(guard[3]) == current:
                cmp = [re.fullmatch(rf"{guard[1]} = (Eq|Ne|Gt|Ge|Lt|Le)\(copy {arg}, move (_\d+)\);", r)
                       for r in prow[:-1]]
                cmp = [c for c in cmp if c]
                if cmp:
                    view = cmp[0][2]
                    require(f"{view} = {_VIEW_READ};" in prow[:-1], f"{f}: guard compares no fresh view read")
                    relation = cmp[0][1]
                    break
            require(not guard or int(guard[3]) == current, f"{f}: path leaves through a non-taken edge")
            for r in prow:
                if not r.startswith("switchInt("):
                    _pure_row(r, f)
            current = p
        require(relation is not None, f"{f}: no view guard for the sign_timeout argument")
        found[f] = (lean, kind, relation)
    require(found.keys() == SITES.keys(), f"sign_timeout call sites {sorted(found)}")
    return found


# ---------------------------------------------------------------------------
# Fresh entry: select_keys' safety write, SafetyRecord::fresh, and enter_height's frame

FRESH_FIELDS = {"prepare": "prepare", "prepare_signature": "signature", "lock": "lock",
                "timeout": "timeout", "high_tc": "highTc", "alternate_tc": "alternateTc",
                "first_prepare": "firstPrepare"}

SELECT_SAFETY = """
19 _28 = std::option::Option::<Me>::None; | ((*_1).31: std::option::Option<machine::Me>) = move _28; | _29 = std::option::Option::<SafetyRecord>::None; | drop(((*_1).32: std::option::Option<safety::SafetyRecord>)) -> [return: bb20, unwind: bb21];
20 ((*_1).32: std::option::Option<safety::SafetyRecord>) = move _29; | _32 = copy ((*_1).20: u64); | _31 = LocalFault::KeyConflict { height: move _32 }; | _30 = Core::local_fault(copy _1, move _31) -> [return: bb22, unwind: bb36];
26 _40 = copy _26; | ((*_1).31: std::option::Option<machine::Me>) = move _40; | _44 = copy _26; | _43 = std::option::Option::<Me>::filter::<{closure@crates/iroha_sumeragi/src/machine/round.rs:387:21: 387:25}>(move _44, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/round.rs:387:21: 387:25}) -> [return: bb27, unwind: bb36];
27 _46 = &((*_1).6: std::vec::Vec<machine::LocalKey>); | _45 = {closure@crates/iroha_sumeragi/src/machine/round.rs:388:23: 388:27} { self: move _46 }; | _42 = std::option::Option::<Me>::and_then::<&machine::LocalKey, {closure@crates/iroha_sumeragi/src/machine/round.rs:388:23: 388:27}>(move _43, move _45) -> [return: bb28, unwind: bb36];
28 _41 = std::option::Option::<&machine::LocalKey>::map::<types::PublicKey, {closure@crates/iroha_sumeragi/src/machine/round.rs:389:18: 389:23}>(move _42, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/round.rs:389:18: 389:23}) -> [return: bb29, unwind: bb36];
30 drop(((*_1).32: std::option::Option<safety::SafetyRecord>)) -> [return: bb31, unwind: bb32];
31 ((*_1).32: std::option::Option<safety::SafetyRecord>) = move _47; | drop(_9) -> [return: bb33, unwind: bb37];
"""

# enter_height's Core callees before the final propose/restore_round: none writes the
# signer state except select_keys (its safety write above). propose at view zero is
# CompiledEnter.fresh_proposal; restore_round belongs to package restart.
ENTRY_CALLEES = {"reset_view", "update_t_max", "prune_probe", "select_keys", "prune_bodies",
                 "take_restore", "config", "topology_of", "propose", "restore_round"}
# enter_height's signer-state writes (CompiledEnter.entryOps: timeout_view none, mine
# defaultMine, high_pqc none) with the values they store; view 0 and awaiting false (bb22).
ENTRY_EFFECTS = {"write Core.high_pqc", "write Core.mine", "write Core.timeout_view"}
ENTRY_WRITES = [
    (4, "((*_1).19: bool) = const true;"),
    (9, "((*_1).19: bool) = const true;"),
    (22, "((*_1).19: bool) = const false;"),
    (22, "((*_1).21: u64) = const 0_u64;"),
    (23, "((*_1).33: std::option::Option<u64>) = move _47;"),
    (27, "((*_1).40: machine::Mine) = move _49;"),
    (39, "((*_1).56: std::option::Option<message::Qc>) = move _61;"),
]
ENTRY_VALUES = [
    (23, "_47 = std::option::Option::<u64>::None;"),
    (24, "_49 = <Mine as Default>::default() -> [return: bb26, unwind: bb90];"),
    (37, "_61 = std::option::Option::<Qc>::None;"),
]
SIGNER_WRITERS = {"try_prepare", "record_vote", "sign_timeout", "persist", "propose_block",
                  "send_proposal", "advance_to", "on_qc", "select_keys", "restore_round",
                  "enter_height", "restore", "retain_first_prepare"}


@lru_cache(maxsize=2)
def fresh_entry(mir):
    writers = {f for f, effects in signer_effects(mir).items()
               if any(not e.startswith("loan LocalKey") and "LocalKey.restore" not in e for e in effects)}
    require(writers == SIGNER_WRITERS - {"restore"}, f"signer writers {sorted(writers ^ (SIGNER_WRITERS - {'restore'}))}")
    # The driver enriches the outgoing record after dequeue. Count this writer
    # in all reach checks, but require an external destination and no Core caller.
    retain = "retain_first_prepare"
    args, body, _ = graph(mir)[retain]
    require(args["_1"] == "&Core" and args["_2"] == "&mut SafetyRecord", "replay dispatch arguments")
    require(not callers(mir, retain), "replay dispatch called inside Core")
    require(signer_effects(mir)[retain] == {"write SafetyRecord.first_prepare"}, "replay dispatch effects")
    require(not ((reach(mir, retain) - {retain}) & SIGNER_WRITERS), "replay dispatch reaches signer writer")
    stores = [(clean, row) for clean, code in body.values() for row in code
              if row.startswith("((*_2).") and " = " in row]
    # A non-Copy signature makes the assignment drop the previous value.
    # Both the normal and unwind paths write the same new pair to field 13.
    target = "((*_2).13: std::option::Option<(safety::RecordedVote, types::signatures::IndividualWire)>) = move _53;"
    require(sorted(stores) == [(False, target), (True, target)],
            "replay dispatch destination")
    blocks = _blocks(mir, "select_keys")
    _match("select_keys", blocks, SELECT_SAFETY)
    stores = sorted(bb for bb, (clean, rows) in blocks.items()
                    if any(r.startswith("((*_1).32: ") for r in rows))
    require(stores == [20, 21, 31, 32] and blocks[21][0] and blocks[32][0], "select_keys safety stores")
    mapped = [r for r in blocks[40][1] if r.startswith("_47 = ")]
    require(len(mapped) == 1 and re.fullmatch(
        r"_47 = std::option::Option::<types::PublicKey>::map::<SafetyRecord, (\{closure@[^}]+\})>\(copy _41, move _48\) "
        r"-> \[return: bb30, unwind: bb36\];", mapped[0]), "select_keys record map")
    closure = re.search(r"\{closure@[^}]+\}", mapped[0])[0]
    owner = [t for t, (locals_, _, _) in graph(mir).items() if t.startswith("select_keys::{closure#")
             and locals_.get("_1", "").endswith(closure)]
    require(len(owner) == 1, "select_keys record closure")
    cblocks = _blocks(mir, owner[0])
    fresh_calls = [r for _, rows in cblocks.values() for r in rows if "SafetyRecord::fresh(" in r]
    require(fresh_calls == ["_0 = SafetyRecord::fresh(move _3, move _4, move _5, move _6, move _7) "
                            "-> [return: bb2, unwind: bb5];"], "record closure calls SafetyRecord::fresh")
    require(not graph(mir)[owner[0]][2], "record closure calls a Core method")
    hits = [f for f in trace._functions(mir)
            if re.fullmatch(r"safety::<impl at crates/iroha_sumeragi/src/safety\.rs:\d+:\d+: \d+:\d+>::fresh", f[0])]
    require(len(hits) == 1, "SafetyRecord::fresh")
    declared, fblocks = trace._graph("SafetyRecord::fresh", hits[0][3])
    require(sorted(fblocks) == [0], "SafetyRecord::fresh blocks")
    rows = fblocks[0][1]
    require(rows[-1] == "return;", "SafetyRecord::fresh return")
    agg = [r for r in rows if r.startswith("_0 = SafetyRecord { ")]
    require(len(agg) == 1, "SafetyRecord::fresh aggregate")
    empty = re.compile(r"(_\d+) = std::option::Option::<(?:\w+|Box<TimeoutCert>|\(RecordedVote, IndividualWire\))>::None;")
    nones = {m[1] for r in rows if (m := empty.fullmatch(r))}
    operands = dict(re.findall(r"(\w+): (?:move|copy) (_\d+)", agg[0]))
    image = {}
    for field, lean in FRESH_FIELDS.items():
        require(field in operands, f"SafetyRecord::fresh field {field}")
        image[lean] = "none" if operands[field] in nones else None
        require(image[lean] == "none", f"SafetyRecord::fresh {field} is not None")
    require(len(rows) == len(nones) + 2, "SafetyRecord::fresh extra statements")
    # enter_height's own writes of the signer state, the view and the awaiting flag.
    effects = signer_effects(mir)
    require(effects["enter_height"] == ENTRY_EFFECTS, f"enter_height signer writes {sorted(effects['enter_height'])}")
    require(effects["select_keys"] == {"write Core.safety"}, f"select_keys signer writes {sorted(effects['select_keys'])}")
    _, eblocks, _ = graph(mir)["enter_height"]
    touched = sorted((bb, r) for bb, (clean, rows) in eblocks.items() if not clean for r in rows
                     if re.match(r"\(\(\*_1\)\.(?:19|21|32|33|40|56): ", r))
    require(touched == ENTRY_WRITES, f"enter_height tracked writes {touched}")
    for bb, row in ENTRY_VALUES:
        require(row in eblocks[bb][1], f"enter_height bb{bb} value {row}")
    for local in ("_47", "_49", "_61"):
        defs = [r for _, (clean, rows) in eblocks.items() if not clean for r in rows if r.startswith(local + " = ")]
        require(len(defs) == 1, f"enter_height {local} assigned {len(defs)} times")
    # enter_height's Core callees and their frame.
    entry = graph(mir)["enter_height"][2]
    direct = {g for g in entry if "::{closure#" not in g}
    require(direct == ENTRY_CALLEES, f"enter_height callees {sorted(direct ^ ENTRY_CALLEES)}")
    for g in direct - {"select_keys", "propose", "restore_round"}:
        hit = reach(mir, g) & SIGNER_WRITERS
        require(not hit, f"enter_height callee {g} reaches signer writer {sorted(hit)}")
    for g in entry - direct:
        require(not (reach(mir, g) & SIGNER_WRITERS), f"enter_height closure {g} writes signer state")
    hit = (reach(mir, "select_keys") - {"select_keys"}) & SIGNER_WRITERS
    require(not hit, f"select_keys reaches {sorted(hit)}")
    return {"frame": sorted(direct - {"select_keys", "propose", "restore_round"})}


# ---------------------------------------------------------------------------
# Generation

_REL = {"Eq": "==", "Ne": "!=", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def _cmp(rel, a, b):
    op = _REL[rel]
    return f"({a} {op} {b})" if op in ("==", "!=") else f"(decide ({a} {op} {b}))"


def _strings(values):
    return "[" + ", ".join(f'"{v}"' for v in sorted(values)) + "]"


@lru_cache(maxsize=2)
def checked(mir):
    trace.frame(mir)  # the frame of Core::handle, Mine::default and the writer families
    _layouts(mir)
    inv = inventory(mir)
    require(inv == WRITERS, f"view/lock/awaiting writers {sorted(set(inv) ^ set(WRITERS))} "
            f"{ {k: sorted(inv.get(k, set()) ^ WRITERS.get(k, set())) for k in set(inv) | set(WRITERS)} }")
    return windows(mir), sites(mir), fresh_entry(mir), routes(mir)


def generate(mir):
    rel, found, entry, via = checked(mir)
    site_names = [found[f][0] for f in SITES]
    arg_rows, reach_rows = [], []
    for f in SITES:
        lean, kind, relation = found[f]
        if kind == "view":
            arg_rows.append(f"  | .{lean}, view, _ => view")
        else:
            arg_rows.append(f"  | .{lean}, _, x => x")
            reach_rows.append(f"  | .{lean}, view, x => {_cmp(relation, 'x', 'view')}")
    reach_rows.append("  | _, _, _ => true")
    return f"""-- Generated by scripts/formal/sumeragi_view_invariant_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledSigningTraceProgram
import Sumeragi.CompiledSigningProgram

/-! # Compiled view writes, `sign_timeout` call sites and fresh-entry signer state

Normal-return projections of the reviewed MIR. `Core.view` is written only by
`advance_to`, `enter_height` and `restore_round`; the lock `Core.high_pqc` only by
`on_qc`, `enter_height` and `restore_round`; `advance_to` is called only by
`sign_timeout`, `on_qc` and `on_verified_tc`. Views are `SigningRefinement.View`
(`u64`). Read from the MIR: the `advance_to` guard `{_REL[rel['advance']]}`, the `on_qc` advance test
`{_REL[rel['learn']]}`, the `on_verified_tc` view test `{_REL[rel['tc']]}`, and the guards of the
`sign_timeout` call sites. -/
namespace Sumeragi.CompiledViewInvariantProgram

open SigningRefinement (View)
open CompiledSigningTraceProgram (LockExit PqcVia)

/-- `advance_to(w, _)` (bb0–bb2): `Core.view` after the call. `awaiting` is read at bb1. -/
def advanceView (view w : View) (awaiting : Bool) : View :=
  if {_cmp(rel['advance'], 'w', 'view')} then view else if awaiting then view else w

/-- `on_qc` after its lock step (bb37–bb42): whether it calls `advance_to(c.view, false)`.
Both the store (bb33–bb35, then `prune_bodies`) and the keep exit (bb32) reach bb37. -/
def learnAdvances (exit : LockExit) (via : PqcVia) (c view : View) : Bool :=
  (exit == .store || exit == .keep) && via != .tc && {_cmp(rel['learn'], 'c', 'view')}

/-- `on_verified_tc` (bb0–bb3, then after its `on_qc(tc.high_pqc, Tc)` call, bb32–bb44): the view
it passes to `advance_to(_, true)`, if it calls it. `checked_add(tc.view, 1)` fails at `u64::MAX`,
where the call returns before any other effect. -/
def tcNext (t view : View) (awaiting : Bool) : Option View :=
  if h : t.val + 1 < 2 ^ 64 then
    if {_cmp(rel['tc'], 't', 'view')} then (if awaiting then none else some ⟨t.val + 1, h⟩) else none
  else none

/-- Every call site of `sign_timeout` in the reducer. -/
inductive TimeoutSite where
  | {" | ".join(site_names)}
  deriving DecidableEq, Repr

/-- The argument each site passes: a fresh read of `Core.view` (`view`) or the site's own
value `x` (`signed_defect`: the proposal view; `timeout_insert`: `w_star`). -/
def siteArg : TimeoutSite → View → View → View
{chr(10).join(arg_rows)}

/-- The comparison with a fresh read of `Core.view` that guards the call (`true` where the
argument is the view itself). -/
def siteReach : TimeoutSite → View → View → Bool
{chr(10).join(reach_rows)}

/-- `SafetyRecord::fresh`: every reservation, signature, lock and TC field is `None`. The
identity fields, the parent CommitQC and the proposal fields are collected in `other`. -/
def freshImage (other : Nat) : CompiledSigningProgram.RecordImage :=
  {{ prepare := none, signature := none, lock := none, timeout := none, highTc := none, other := other }}

/-- `select_keys`' write of `Core.safety`: `None` on a key conflict (bb19–bb20), otherwise the
fresh record of the selected signing key, if any (bb40, bb30–bb31). -/
def selectedSafety (conflict : Bool) (key : Option Nat) (other : Nat) :
    Option CompiledSigningProgram.RecordImage :=
  if conflict then none else key.map fun _ => freshImage other

/-- Writers of `Core.view`, `Core.high_pqc` and `Core.awaiting`, and the callers of `advance_to`. -/
def viewWriters : List String := {_strings(k for k, v in WRITERS.items() if 'write Core.view' in v)}
def lockWriters : List String := {_strings(k for k, v in WRITERS.items() if any('high_pqc' in e for e in v))}
def awaitingWriters : List String := {_strings(k for k, v in WRITERS.items() if 'write Core.awaiting' in v)}
def advanceCallers : List String := {_strings(ADVANCE_CALLERS)}

/-- `Core` calls inside the windows between a lock store and its advance, and between the
reads identified with one observation. None reaches `sign_timeout`, a writer of the view,
the lock or `awaiting`, `on_qc` or `on_verified_tc`. -/
def learnWindow : List String := {_strings(LOCK_PREFIX + LEARN_WINDOW)}
def tcWindow : List String := {_strings(TC_WINDOW)}

/-- Every call site of `on_qc` with its constant route; `PqcVia::Tc` is built only in
`on_verified_tc`. -/
def onQcRoutes : List (String × PqcVia) :=
  [{", ".join(f'("{f}", .{via[f]})' for f in sorted(via))}]

/-- `enter_height`'s `Core` callees before the final `propose` that reach no signer write. -/
def entryFrame : List String := {_strings(entry['frame'])}

end Sumeragi.CompiledViewInvariantProgram
"""


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled view invariant matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
