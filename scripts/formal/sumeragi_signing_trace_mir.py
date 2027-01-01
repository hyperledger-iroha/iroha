#!/usr/bin/env python3
"""Compile the signing-trace inputs of the pinned reducer: the `on_qc` lock step and the
frame of `Core::handle` over the signer state. All results concern normal calls.

The frame is computed from the MIR. Starting at `Core::handle`, it follows every call
of a `Core` method and every closure a reached function creates, and stops at
`enter_height` (the trace ends there). It fails closed on a callee it cannot classify:
a trait object or function pointer outside the reviewed list, a `Core` method it cannot
resolve, or a `Core` reference handed to anything that is not a `Core` method. Every
direct write and mutable loan of the tracked state (`Core.safety`, `Core.timeout_view`,
`Core.high_pqc`, `Core.mine`, every `SafetyRecord` and `Mine` field, `LocalKey.restore`)
in a reached function must be one of the writer families the Lean trace models.
"""
from __future__ import annotations

import argparse
from functools import lru_cache
import re

import sumeragi_reducer_mir as reader
from sumeragi_reducer_mir import Unsupported
import sumeragi_signing_mir as signing
from isi_catalog import ROOT

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledSigningTraceProgram.lean"
MACHINE = "crates/iroha_sumeragi/src/machine/"


def _require(test, detail):
    if not test:
        raise Unsupported(f"signing trace MIR: {detail}")


# ---------------------------------------------------------------------------
# MIR functions

_DECLARATION = re.compile(r" *(?:debug [^;]+;|let (?:mut )?_\d+: .+;|scope \d+ \{|\}|)")
_INSTRUCTION = re.compile(r"        \S.*;")


@lru_cache(maxsize=2)
def _functions(mir):
    """Every MIR function as (name, params, ret, body). All headers must parse."""
    out = []
    for m in re.finditer(r"^fn .*$", mir, re.M):
        name, params, result = reader.function_header(m[0])
        end = mir.find("\n}", m.end())
        _require(end >= 0, f"unterminated {name}")
        out.append((name, params, result, mir[m.end():end]))
    _require(out and len(out) == len(re.findall(r"^fn ", mir, re.M)), "unrecognized function header")
    return tuple(out)


def _graph(name, body):
    """Strictly parse declarations and blocks. Storage markers are dropped."""
    lines = body.splitlines()
    start = next((i for i, line in enumerate(lines) if line.startswith("    bb")), None)
    _require(start is not None, f"no blocks in {name}")
    locals_ = {}
    for line in lines[:start]:
        _require(_DECLARATION.fullmatch(line), f"{name} declaration {line}")
        if m := re.fullmatch(r" +let (?:mut )?(_\d+): (.+);", line):
            locals_[m[1]] = signing._writer_type(m[2])
    graph = {}
    i = start
    while i < len(lines):
        header = re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", lines[i])
        _require(header, f"{name}: {lines[i]}")
        bb = int(header[1])
        _require(bb not in graph, f"duplicate {name} bb{bb}")
        rows = []
        i += 1
        while i < len(lines) and lines[i] != "    }":
            _require(_INSTRUCTION.fullmatch(lines[i]), f"{name} bb{bb}: {lines[i]}")
            if not re.fullmatch(r"        Storage(?:Live|Dead)\(_\d+\);", lines[i]):
                rows.append(lines[i].strip())
            i += 1
        _require(i < len(lines) and rows, f"unfinished {name} bb{bb}")
        graph[bb] = (bool(header[2]), rows)
        i += 1
        while i < len(lines) and not lines[i]:
            i += 1
    return locals_, graph


_NONCALL = re.compile(r"(?:return|resume|unreachable|goto -> bb\d+|"
                      r"(?:switchInt|assert|drop)\(.+\) -> .+);")


def _call(row):
    """Split a call terminator into (callee, args); None for other rows."""
    if " -> " not in row or _NONCALL.fullmatch(row):
        return None
    head = row.split(" -> ", 1)[0]
    rhs = head.split(" = ", 1)[1] if re.match(r"[^(]*? = ", head) else head
    _require(rhs.endswith(")"), f"unrecognized terminator {row}")
    depth = 0
    for k in range(len(rhs) - 1, -1, -1):
        depth += {")": 1, "(": -1}.get(rhs[k], 0)
        if depth == 0:
            return rhs[:k], rhs[k + 1:-1]
    raise Unsupported(f"signing trace MIR: unbalanced call {row}")


# ---------------------------------------------------------------------------
# Frame of Core::handle

CORE_METHOD = re.compile(r"(?:\w+::)*(?:<impl Core>|Core)::(\w+)(?:::<.*>)?")
DYNAMIC = re.compile(r"<dyn .*|(?:move|copy) _\d+|\(\*.+\)|<fn\(.*")

# Reviewed trait-object callees. None receives a Core reference (checked below).
DYNAMIC_CALLEES = {
    ("sign", "<dyn Signer as Signer>::sign"),
    ("record_vote", "<dyn Signer as Signer>::sign_prepare"),
    ("send_proposal::{closure#7}", "<dyn Signer as Signer>::sign_proposal"),
    ("on_echo", "<dyn crypto::Crypto as crypto::Crypto>::verify"),
    # The author hashes the admitted payload before reserving the proposal.
    # The own-proposal translator checks the exact receiver and payload borrow.
    ("request_authoring", "<dyn crypto::Crypto as crypto::Crypto>::hash_payload"),
}

# The tracked state: every write or mutable loan of it is a signer write.
TRACKED = (("Core", "Core", {"safety", "timeout_view", "high_pqc", "mine"}),
           ("LocalKey", "machine::LocalKey", {"restore"}),
           ("SafetyRecord", "SafetyRecord", None), ("Mine", "Mine", None))

# Writer families of the Lean trace (`CompiledSigningTrace.Seg`).
WRITERS = {
    "try_prepare": ("prepare", {"loan Core.safety", "write SafetyRecord.prepare",
                                "write SafetyRecord.prepare_signature"}),
    "record_vote": ("vote", {"loan Core.safety", "write Core.mine", "write Mine.commit",
                             "write Mine.prepare", "write SafetyRecord.prepare_signature"}),
    "sign_timeout": ("timeout", {"loan Core.safety", "write Core.mine", "write Core.timeout_view",
                                 "write Mine.timeout", "write SafetyRecord.timeout"}),
    "persist": ("persist", {"loan Core.safety", "loan SafetyRecord.high_tc",
                            "loan SafetyRecord.alternate_tc", "loan SafetyRecord.lock"}),
    "propose_block": ("proposal", {"loan Core.safety", "write SafetyRecord.proposal",
                                   "write SafetyRecord.proposal_signature"}),
    "send_proposal": ("proposal", {"loan Core.safety", "write Core.mine", "write Mine.proposal",
                                   "write SafetyRecord.proposal_signature"}),
    "advance_to": ("advance", {"loan Core.mine", "loan Mine.timeout", "write Core.mine"}),
    "on_qc": ("learn", {"write Core.high_pqc"}),
}

# Restart and fresh-height writers: out of scope, so they must not be reached.
EXCLUDED = ("restore", "restore_round", "take_restore", "select_keys", "blank", "enter_height")

# Joined units: the only callees that can reach a signer write. Each other callee is pure.
UNITS = {
    "try_prepare": {"persist", "cast_vote"},
    "cast_vote": {"record_vote", "pool_insert"},
    "record_vote": {"persist"},
    "try_commit": {"persist", "cast_vote"},
    "sign_timeout": {"advance_to", "persist", "timeout_insert"},
    "advance_to": {"propose"},
    "persist": set(),
    "build_timeout": set(),
    "route": set(),
}

# Core calls in the pinned on_qc prefix before the lock store (commit_height is an exit).
LOCK_PREFIX_CALLEES = ("verify_qc_cached", "signer_keys", "my_index", "proxy_tail_of")

# Callers of the callee-only writers.
CALLERS = {"record_vote": {"cast_vote"}, "cast_vote": {"try_prepare", "try_commit"}}

# Every constructor of a released own vote or timeout, and every caller of route.
RELEASES = {
    "WireMessage::Vote": {"route", "replay_prepare"},
    "WireMessage::Timeout": {"sign_timeout", "rebroadcast"},
    "route": {"cast_vote", "raise_stage", "retransmit_tick"},
}


def _short(name):
    tail = name.split(">::", 1)[1] if ">::" in name else name
    return tail


@lru_cache(maxsize=2)
def frame(mir):
    """Return the checked frame facts: reached functions, writers, cuts and releases."""
    layouts = {}
    for typ, aggregate, selected in TRACKED:
        layout = signing.fields(mir, aggregate)
        _require(selected is None or selected <= layout.keys(), f"missing tracked field in {aggregate}")
        layouts[typ] = {i: f for f, i in layout.items() if selected is None or f in selected}

    core, closures, info = {}, {}, {}
    machine = [f for f in _functions(mir) if MACHINE in f[0] and "<impl at" in f[0]]
    for name, params, ret, body in machine:
        tail = _short(name)
        if "::{closure#" not in tail and re.match(r"_1: &(?:mut )?Core(?:,|$)", params):
            _require(tail not in core, f"duplicate Core method {tail}")
            core[tail] = name
    for name, params, ret, body in machine:
        tail = _short(name)
        if "::{closure#" in tail:
            if core.get(tail.split("::{closure#", 1)[0]) != name.split("::{closure#", 1)[0]:
                continue
            cid = re.match(r"_1: (?:&(?:mut )?)?(\{closure@[^}]+\})", params)
            _require(cid and cid[1] not in closures, f"closure identity {tail}")
            closures[cid[1]] = tail
        elif core.get(tail) != name:
            continue
        _require(tail not in info, f"duplicate item {tail}")
        locals_ = {"_0": signing._writer_type(ret)}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", params):
            locals_[m[1]] = signing._writer_type(m[2])
        info[tail] = (name, locals_, body)

    graph = {}

    def load(f):
        if f not in graph:
            name, params_locals, body = info[f]
            declared, blocks = _graph(f, body)
            graph[f] = ({**params_locals, **declared}, blocks)
        return graph[f]

    reached, todo = {"handle"}, ["handle"]
    _require("handle" in info, "Core::handle")
    edges, cuts, dynamic = {}, set(), set()
    while todo:
        f = todo.pop()
        locals_, blocks = load(f)
        out = set()
        body = info[f][2]
        for cid, closure in closures.items():
            if cid in body:
                out.add(closure)
        for clean, rows in blocks.values():
            for row in rows:
                call = _call(row)
                if call is None:
                    continue
                callee, args = call
                if m := CORE_METHOD.fullmatch(callee):
                    _require(m[1] in core, f"unresolved Core method {callee} in {f}")
                    if m[1] == "enter_height":
                        cuts.add(f)
                        out.add("enter_height")
                        continue
                    out.add(m[1])
                    continue
                if DYNAMIC.fullmatch(callee):
                    dynamic.add((f, callee))
                for token in re.findall(r"_\d+", args):
                    _require(not re.search(r"\bCore\b", locals_.get(token, "")),
                             f"Core reference passed to {callee} in {f}")
        edges[f] = out
        for g in out - {"enter_height"}:
            if g not in reached:
                reached.add(g)
                todo.append(g)
    _require(dynamic == DYNAMIC_CALLEES, f"dynamic callees {sorted(dynamic ^ DYNAMIC_CALLEES)}")
    tails = {_short(f[0]) for f in machine}
    for f in EXCLUDED:
        _require(f in tails and f not in reached, f"excluded writer {f} reachable or missing")

    effects = {}
    for f in reached:
        locals_, blocks = load(f)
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
                _require(not re.search(r"\bas \*mut\b|&raw mut \(\*_1\)", rhs), f"raw Core pointer in {f}")
        if found:
            effects[f] = found
    _require(effects.keys() == WRITERS.keys(),
             f"signer writers {sorted(effects.keys() ^ WRITERS.keys())}")
    for f, (_, expected) in WRITERS.items():
        _require(effects[f] == expected, f"{f} writes {sorted(effects[f] ^ expected)}")

    impure = set(effects) | {"enter_height"}
    changed = True
    while changed:
        changed = False
        for f, out in edges.items():
            if f not in impure and out & impure:
                impure.add(f)
                changed = True
    for unit, allowed in UNITS.items():
        _require(unit in edges, f"unit {unit} unreached")
        direct = {g for g in edges[unit] if g in impure and "::{closure#" not in g}
        _require(direct == allowed, f"{unit} reaches signer writes through {sorted(direct ^ allowed)}")
        _require(not any(g in impure for g in edges[unit] if "::{closure#" in g), f"{unit} closure writes")
    for f in LOCK_PREFIX_CALLEES:
        _require(f in edges and f not in impure, f"on_qc prefix callee {f} reaches a signer write")
    callers = {}
    for f, out in edges.items():
        for g in out:
            callers.setdefault(g, set()).add(f)
    for f, allowed in CALLERS.items():
        _require(callers.get(f, set()) == allowed, f"callers of {f}: {sorted(callers.get(f, set()))}")

    releases = {k: set() for k in RELEASES}
    for f in reached:
        _, blocks = load(f)
        for clean, rows in blocks.values():
            for row in rows:
                for ctor in ("WireMessage::Vote", "WireMessage::Timeout"):
                    if re.search(r"= (?:message::)?" + ctor + r"\(", row):
                        releases[ctor].add(f)
    releases["route"] = callers.get("route", set())
    _require(releases == RELEASES, f"release sites {releases}")
    _check_proposal_loans(load)
    _check_advance(load, mir)
    return {"reached": len(reached), "writers": WRITERS, "cuts": sorted(cuts),
            "dynamic": sorted(dynamic), "releases": RELEASES, "units": UNITS}


def _check_proposal_loans(load):
    """`propose_block` and `send_proposal` use their record loan only for proposal fields."""
    for f in ("propose_block", "send_proposal"):
        locals_, blocks = load(f)
        rows = [row for _, rs in blocks.values() for row in rs]
        loans = [m[1] for row in rows if (m := re.fullmatch(
            r"(_\d+) = &mut \(\(\*_1\)\.\d+: std::option::Option<safety::SafetyRecord>\);", row))]
        _require(len(loans) == 1, f"{f} record loans")
        opt = [m[1] for row in rows if (m := re.fullmatch(
            r"(_\d+) = std::option::Option::<SafetyRecord>::as_mut\(move " + loans[0] + r"\) -> .+;", row))]
        _require(len(opt) == 1, f"{f} as_mut")
        refs = [m[1] for row in rows if (m := re.fullmatch(
            r"(_\d+) = move \(\(" + opt[0] + r" as Some\)\.0: &mut safety::SafetyRecord\);", row))]
        _require(len(refs) == 1, f"{f} record reference")
        for row in rows:
            for token in (opt[0], refs[0]):
                for use in re.finditer(r"\b" + token + r"\b", row):
                    ok = re.fullmatch(
                        rf"{opt[0]} = .*as_mut\(move {loans[0]}\).*|_\d+ = discriminant\({opt[0]}\);|"
                        rf"{refs[0]} = move \(\({opt[0]} as Some\).*|"
                        rf".*\(\*{refs[0]}\)\.[56]: .*", row)
                    _require(ok, f"{f} record use {row}")


ADVANCE_ROWS = {
    4: ["((*_1).34: std::option::Option<machine::Held>) = move _8;", "((*_1).28: bool) = const false;",
        "_11 = &mut (((*_1).40: machine::Mine).3: std::option::Option<message::TimeoutVote>);",
        "_10 = std::option::Option::<TimeoutVote>::take(move _11) -> [return: bb6, unwind continue];"],
    6: ["_12 = <Mine as Default>::default() -> [return: bb7, unwind: bb31];"],
    7: ["_9 = Mine { proposal: move (_12.0: std::option::Option<message::Proposal>), "
        "prepare: move (_12.1: std::option::Option<message::Vote>), "
        "commit: move (_12.2: std::option::Option<message::Vote>), timeout: move _10 };",
        "drop(((*_1).40: machine::Mine)) -> [return: bb8, unwind: bb9];"],
    8: ["((*_1).40: machine::Mine) = move _9;",
        "drop((_12.3: std::option::Option<message::TimeoutVote>)) -> [return: bb10, unwind continue];"],
    28: ["switchInt(copy _3) -> [0: bb30, otherwise: bb29];"],
    29: ["_40 = propose::<impl Core>::propose(copy _1) -> [return: bb30, unwind continue];"],
}
MINE_DEFAULT = [
    "_1 = <std::option::Option<message::Proposal> as Default>::default() -> [return: bb1, unwind continue];",
    "_2 = <std::option::Option<Vote> as Default>::default() -> [return: bb2, unwind: bb7];",
    "_3 = <std::option::Option<Vote> as Default>::default() -> [return: bb3, unwind: bb6];",
    "_4 = <std::option::Option<TimeoutVote> as Default>::default() -> [return: bb4, unwind: bb5];",
    "_0 = Mine { proposal: move _1, prepare: move _2, commit: move _3, timeout: move _4 };",
]


def _check_advance(load, mir):
    """`advance_to` resets the own Prepare and Commit, keeps the timeout and proposes only via a TC."""
    _, blocks = load("advance_to")
    _require(sorted(blocks) == list(range(33)), "advance_to block set")
    for bb, rows in ADVANCE_ROWS.items():
        _require(bb in blocks and not blocks[bb][0] and blocks[bb][1] == rows, f"advance_to bb{bb}")
    proposing = [bb for bb, (_, rows) in blocks.items() if any("::propose(" in r for r in rows)]
    targets = [bb for bb, (_, rows) in blocks.items() if any(re.search(r"\bbb29\b", r) for r in rows)]
    _require(proposing == [29] and targets == [28], "advance_to propose guard")
    stores = [bb for bb, (_, rows) in blocks.items() if any(r.startswith("((*_1).40: machine::Mine) =") for r in rows)]
    _require(sorted(stores) == [8, 9] and blocks[9][0], "advance_to Mine stores")
    hits = [f for f in _functions(mir) if re.fullmatch(r"machine::<impl at " + re.escape(MACHINE)
            + r"mod\.rs:\d+:\d+: \d+:\d+>::default", f[0]) and f[2] in ("Mine", "machine::Mine")]
    _require(len(hits) == 1, "Mine::default")
    _, default = _graph("Mine::default", hits[0][3])
    # Dropping the non-Copy votes on unwind must never reach a normal successor.
    expected = {bb: (False, [row]) for bb, row in enumerate(MINE_DEFAULT[:4])}
    expected[4] = (False, [MINE_DEFAULT[4], "return;"])
    for bb, local in ((5, 3), (6, 2), (7, 1)):
        expected[bb] = (True, [f"drop(_{local}) -> [return: bb{bb + 1}, unwind terminate(cleanup)];"])
    expected[8] = (True, ["resume;"])
    _require(default == expected, "Mine::default rows")


# ---------------------------------------------------------------------------
# on_qc lock step

LOCK_TILE = '''0 _122 = const false; | _120 = const false; | _123 = const false; | _121 = const false; | _122 = const true; | _5 = &(_2.0: message::VoteKind); | _6 = const machine::votes::<impl machine::Core>::on_qc::promoted[5]; | _4 = <VoteKind as PartialEq>::eq(move _5, move _6) -> [return: bb1, unwind: bb89];
1 switchInt(move _4) -> [0: bb7, otherwise: bb2];
2 _9 = &_3; | _10 = const machine::votes::<impl machine::Core>::on_qc::promoted[0]; | _8 = <PqcVia as PartialEq>::eq(move _9, move _10) -> [return: bb3, unwind: bb89];
3 switchInt(move _8) -> [0: bb5, otherwise: bb4];
4 _7 = Via::Formed; | goto -> bb6;
5 _7 = Via::Qc; | goto -> bb6;
6 _122 = const false; | _11 = move _2; | _12 = copy _7; | _0 = round::<impl Core>::commit_height(copy _1, move _11, move _12) -> [return: bb91, unwind: bb89];
7 _13 = copy ((*_1).19: bool); | switchInt(move _13) -> [0: bb8, otherwise: bb80];
8 _15 = copy (_2.3: u64); | _16 = copy ((*_1).20: u64); | _14 = Ne(move _15, move _16); | switchInt(move _14) -> [0: bb9, otherwise: bb80];
9 _18 = &_3; | _19 = const machine::votes::<impl machine::Core>::on_qc::promoted[4]; | _17 = <PqcVia as PartialEq>::eq(move _18, move _19) -> [return: bb10, unwind: bb89];
10 switchInt(move _17) -> [0: bb16, otherwise: bb11];
11 _22 = &((*_1).56: O<message::Qc>); | _21 = O::<Qc>::as_ref(move _22) -> [return: bb12, unwind: bb89];
12 _24 = &(_2.4: u64); | _23 = λ0 { c: move _24 }; | _20 = O::<&Qc>::is_some_and::<λ0>(move _21, move _23) -> [return: bb13, unwind: bb89];
13 switchInt(move _20) -> [0: bb14, otherwise: bb80];
14 _26 = &_2; | _25 = Core::verify_qc_cached(copy _1, copy _26) -> [return: bb15, unwind: bb89];
15 switchInt(move _25) -> [0: bb80, otherwise: bb16];
16 _30 = copy (_2.4: u64); | _31 = copy (_2.5: types::Hash32); | _29 = (move _30, move _31); | _27 = copy (_29.0: u64); | _28 = copy (_29.1: types::Hash32); | _33 = &(*_1); | _34 = &_2; | _32 = Core::signer_keys(move _33, copy _34) -> [return: bb17, unwind: bb89];
17 _120 = const true; | _37 = copy ((*_1).21: u64); | _36 = Ge(copy _27, move _37); | switchInt(move _36) -> [0: bb19, otherwise: bb18];
18 _39 = &((*_1).23: topology::Topology); | _38 = Topology::round(move _39, copy _27) -> [return: bb20, unwind: bb87];
19 _35 = const false; | goto -> bb23;
20 _42 = &(_2.7: types::Bitmap); | _41 = types::Bitmap::ones(move _42) -> [return: bb21, unwind: bb73];
21 _40 = &mut _41; | _44 = &_38; | _43 = λ1 { round: move _44 }; | _35 = <FlatMap<Enumerate<std::slice::Iter<'_, u8>>, std::iter::Map<Filter<std::ops::Range<u32>, {closure@crates/iroha_sumeragi/src/types.rs:223:25: 223:35}>, {closure@crates/iroha_sumeragi/src/types.rs:224:22: 224:32}>, {closure@crates/iroha_sumeragi/src/types.rs:221:44: 221:64}> as Iterator>::any::<λ1>(move _40, move _43) -> [return: bb22, unwind: bb73];
22 drop(_38) -> [return: bb23, unwind: bb87];
23 _48 = &_3; | _49 = const machine::votes::<impl machine::Core>::on_qc::promoted[3]; | _47 = <PqcVia as PartialEq>::eq(move _48, move _49) -> [return: bb24, unwind: bb87];
24 switchInt(move _47) -> [0: bb26, otherwise: bb25];
25 _52 = &(*_1); | _51 = Core::my_index(move _52) -> [return: bb27, unwind: bb87];
26 _46 = const false; | goto -> bb29;
27 _50 = &_51; | _56 = &(*_1); | _55 = Core::proxy_tail_of(move _56, copy _27) -> [return: bb28, unwind: bb87];
28 _54 = O::<u32>::Some(move _55); | _53 = &_54; | _46 = <O<u32> as PartialEq>::eq(move _50, move _53) -> [return: bb92, unwind: bb87];
29 _58 = &_2; | _57 = λ2 { c: move _58 }; | _45 = core::bool::<impl bool>::then::<Qc, λ2>(move _46, move _57) -> [return: bb30, unwind: bb87];
30 _121 = const true; | _61 = &((*_1).56: O<message::Qc>); | _60 = O::<Qc>::as_ref(move _61) -> [return: bb31, unwind: bb85];
31 _63 = &_27; | _62 = λ3 { view: move _63 }; | _59 = O::<&Qc>::is_none_or::<λ3>(move _60, move _62) -> [return: bb32, unwind: bb85];
32 switchInt(move _59) -> [0: bb37, otherwise: bb33];
33 _66 = &_2; | _65 = <Qc as Clone>::clone(move _66) -> [return: bb34, unwind: bb85];
34 _64 = O::<Qc>::Some(move _65); | drop(((*_1).56: O<message::Qc>)) -> [return: bb35, unwind: bb36];
35 ((*_1).56: O<message::Qc>) = move _64; | _67 = Core::prune_bodies(copy _1) -> [return: bb93, unwind: bb85];
36! ((*_1).56: O<message::Qc>) = move _64; | goto -> bb85;
91 goto -> bb80;
92 goto -> bb29;
93 goto -> bb37;'''

# Every block of on_qc is numbered; an added or removed block fails the check.
LOCK_BLOCKS = 98

LOCK_CLOSURES = {
    0: ["_3 = copy ((*_2).4: u64);", "_5 = no_retag copy (_1.0: &u64);", "_4 = copy (*_5);",
        "_0 = REL(move _3, move _4);", "return;"],
    2: None,
    3: ["_5 = no_retag copy (_1.0: &u64);", "_3 = copy (*_5);", "_4 = copy ((*_2).4: u64);",
        "_0 = REL(move _3, move _4);", "return;"],
}
DISCRIMINANT_EQ = ["_3 = discriminant((*_1));", "_4 = discriminant((*_2));", "_0 = Eq(copy _3, copy _4);", "return;"]
VIA = {"Wire": "PqcVia.wire", "Timeout": "PqcVia.timeout", "Tc": "PqcVia.tc", "Formed": "PqcVia.formed"}


def _lock_items(mir):
    found = {}
    for name, params, ret, body in _functions(mir):
        m = re.fullmatch(r"votes::<impl at " + re.escape(MACHINE) + r"votes\.rs:\d+:\d+: \d+:\d+>::"
                         r"on_qc(::\{closure#(\d+)\})?", name)
        if m:
            key = int(m[2]) if m[1] else "on_qc"
            _require(key not in found, f"duplicate on_qc item {key}")
            found[key] = (params, ret, body)
    _require(set(found) == {"on_qc", 0, 1, 2, 3}, "on_qc family")
    return found


def _expand(row, closures):
    for short, full in closures.items():
        row = row.replace(short, full)
    return re.sub(r"(?<![\w:])O\b", "std::option::Option", row)


@lru_cache(maxsize=2)
def lock_checked(mir):
    """Check the on_qc prefix up to the lock store and decode its comparisons."""
    core = signing.fields(mir, "Core")
    qc = signing.fields(mir, "Qc")
    _require(all(core.get(k) == v for k, v in {"awaiting": 19, "height": 20, "view": 21, "high_pqc": 56}.items()),
             "Core layout")
    _require(all(qc.get(k) == v for k, v in {"kind": 0, "height": 3, "view": 4, "block_hash": 5,
                                              "result": 6}.items()), "Qc layout")
    items = _lock_items(mir)
    params, ret, body = items["on_qc"]
    _require(params == "_1: &mut Core, _2: Qc, _3: PqcVia" and ret == "()", "on_qc signature")
    closures = {}
    for k in (0, 1, 2, 3):
        cid = re.match(r"(?:&mut )?(\{closure@[^}]+\})", items[k][0].removeprefix("_1: "))
        _require(cid, f"on_qc closure {k}")
        closures[f"λ{k}"] = cid[1]
    _, graph = _graph("on_qc", body)
    _require(sorted(graph) == list(range(LOCK_BLOCKS)), "on_qc block set")
    relations = {}
    for line in LOCK_TILE.splitlines():
        label, _, operations = line.partition(" ")
        bb = int(label.removesuffix("!"))
        _require(bb in graph and graph[bb][0] == label.endswith("!"), f"on_qc bb{bb} kind")
        expected = [_expand(op, closures) for op in operations.split(" | ")]
        rows = graph[bb][1]
        _require(len(rows) == len(expected), f"on_qc bb{bb} instruction count")
        for row, wanted in zip(rows, expected, strict=True):
            if m := re.match(r"(_\d+ = )(Eq|Ne|Gt|Ge|Lt|Le)\(", wanted):
                actual = re.match(r"(_\d+ = )(Eq|Ne|Gt|Ge|Lt|Le)\(", row)
                _require(actual, f"on_qc bb{bb} missing comparison")
                relations[bb] = actual[2]
                wanted = wanted[:m.start(2)] + actual[2] + wanted[m.end(2):]
            _require(row == wanted, f"on_qc bb{bb}: {row}")
    stores = [bb for bb, (_, rows) in graph.items() if any(r.startswith("((*_1).56: ") for r in rows)]
    _require(sorted(stores) == [35, 36], "on_qc high_pqc stores")
    for k, rows in LOCK_CLOSURES.items():
        if rows is None:
            continue
        _, g = _graph(f"on_qc::{{closure#{k}}}", items[k][2])
        _require(list(g) == [0], f"on_qc closure {k} blocks")
        actual = g[0][1]
        _require(len(actual) == len(rows), f"on_qc closure {k} rows")
        for row, wanted in zip(actual, rows, strict=True):
            if "REL(" in wanted:
                m = re.fullmatch(r"_0 = (Eq|Ne|Gt|Ge|Lt|Le)\(move _3, move _4\);", row)
                _require(m, f"on_qc closure {k} comparison")
                relations[f"closure{k}"] = m[1]
            else:
                _require(row == wanted, f"on_qc closure {k}: {row}")
    promoted = {}
    for m in re.finditer(r"^const votes::<impl at " + re.escape(MACHINE) + r"votes\.rs:\d+:\d+: \d+:\d+>::"
                         r"on_qc::promoted\[(\d+)\]: &(\w+) = \{\n(?:    let [^\n]*\n)*\n    bb0: \{\n"
                         r"        _1 = (\w+)::(\w+);\n        _0 = &_1;\n        return;\n    \}\n\}", mir, re.M):
        promoted[int(m[1])] = (m[2], m[3], m[4])
    _require(promoted.get(5) == ("VoteKind", "VoteKind", "Commit"), "on_qc promoted[5]")
    for k in (0, 3, 4):
        _require(k in promoted and promoted[k][:2] == ("PqcVia", "PqcVia") and promoted[k][2] in VIA,
                 f"on_qc promoted[{k}]")
    for typ, path in (("PqcVia", "machine/mod.rs"), ("VoteKind", "message.rs")):
        hits = [f for f in _functions(mir) if f[1] == f"_1: &{typ}, _2: &{typ}" and f[2] == "bool"
                and re.fullmatch(r"[\w:]*<impl at crates/iroha_sumeragi/src/" + re.escape(path)
                                 + r":\d+:\d+: \d+:\d+>::eq", f[0])]
        _require(len(hits) == 1, f"{typ} PartialEq")
        _, g = _graph(f"{typ}::eq", hits[0][3])
        _require(list(g) == [0] and g[0][1] == DISCRIMINANT_EQ, f"{typ} PartialEq rows")
    return graph, relations, {k: VIA[v[2]] for k, v in promoted.items() if v[0] == "PqcVia"}


_REL = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def _decide(rel, a, b):
    return f"(decide ({a} {_REL[rel]} {b}))"


def lock_generate(mir):
    graph, relations, via = lock_checked(mir)
    rows = {bb: rows for bb, (clean, rows) in graph.items() if not clean}
    some = _decide(relations["closure0"], "q.view", "i.candidate.view")
    none_or = _decide(relations["closure3"], "i.candidate.view", "q.view")
    switches = {
        1: "i.commit", 3: f"(i.via == {via[0]})", 7: "i.awaiting",
        8: _decide(relations[8], "i.qcHeight", "i.height"),
        10: f"(i.via == {via[4]})", 13: f"(i.high.any fun q => {some})", 15: "i.verified",
        17: "UNUSED", 24: "UNUSED", 32: f"(i.high.all fun q => {none_or})",
    }
    exit_ = signing._ct_walk(rows, 0, {6: ".commitHeight", 80: ".dropped", 33: ".store", 37: ".keep"}, switches)
    _require("UNUSED" not in exit_, "on_qc lock decision depends on an unmodeled switch")
    return f"""
/-- `PqcVia`: how `on_qc` received the PrepareQC. -/
inductive PqcVia where
  | wire | timeout | tc | formed
  deriving DecidableEq, Repr

/-- Observations of one `on_qc(c, via)` call before its lock store. `verified` is the
result of `verify_qc_cached(&c)`, read only for a certificate from the wire. -/
structure LockInput where
  commit : Bool
  via : PqcVia
  awaiting : Bool
  height : UInt64
  qcHeight : UInt64
  candidate : CommitSelection.Candidate
  high : Option CommitSelection.Candidate
  verified : Bool

/-- Exits of the `on_qc` prefix: the CommitQC tail call, a return, the lock store, or
the continuation without a store. -/
inductive LockExit where
  | commitHeight | dropped | store | keep
  deriving DecidableEq, Repr

/-- The compiled decision of `on_qc` up to `self.high_pqc = Some(c.clone())`. -/
def lockExit (i : LockInput) : LockExit :=
  {exit_}

/-- `Core.high_pqc` after the prefix. -/
def lockHigh (i : LockInput) : Option CommitSelection.Candidate :=
  if lockExit i == .store then some i.candidate else i.high
"""


# ---------------------------------------------------------------------------
# Inventory as Lean data


def _lean_strings(values):
    return "[" + ", ".join(f'"{v}"' for v in values) + "]"


def frame_generate(mir):
    facts = frame(mir)
    writers = ",\n    ".join(f'("{f}", .{family})' for f, (family, _) in sorted(facts["writers"].items()))
    dynamic = ",\n    ".join(f'("{f}", "{c}")' for f, c in facts["dynamic"])
    return f"""
/-- The writer families of the trace. `vote` is `record_vote`, reached only through
`cast_vote` from `try_prepare` and `try_commit`. -/
inductive Family where
  | prepare | vote | timeout | persist | proposal | advance | learn
  deriving DecidableEq, Repr

/-- Every function reached from `Core::handle` (cut at `enter_height`) that writes or
mutably borrows the signer state, with its family. {facts["reached"]} functions are reached. -/
def frameWriters : List (String × Family) := [
    {writers}]

/-- Functions that call `enter_height`: the trace ends at such a call. -/
def heightCuts : List String := {_lean_strings(facts["cuts"])}

/-- The reviewed trait-object callees reached from `Core::handle`. None receives a
`Core` reference. -/
def dynamicCallees : List (String × String) := [
    {dynamic}]

/-- Constructors of released own votes and timeouts, and the callers of `route`. -/
def voteReleases : List String := {_lean_strings(sorted(facts["releases"]["WireMessage::Vote"]))}
def timeoutReleases : List String := {_lean_strings(sorted(facts["releases"]["WireMessage::Timeout"]))}
def routeCallers : List String := {_lean_strings(sorted(facts["releases"]["route"]))}
"""


def generate(mir):
    header = """-- Generated by scripts/formal/sumeragi_signing_trace_mir.py.
import Sumeragi.CommitSelection

namespace Sumeragi.CompiledSigningTraceProgram
"""
    return header + lock_generate(mir) + frame_generate(mir) + "\nend Sumeragi.CompiledSigningTraceProgram\n"


def check_trace(mir, expected):
    if generate(mir) != expected:
        raise Unsupported("compiled signing trace program changed; regenerate and review")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=__import__("pathlib").Path, help="read a retained reducer MIR file")
    args = parser.parse_args(argv)
    try:
        mir = args.mir.read_text() if args.mir else reader.compile_mir()
        if args.check:
            check_trace(mir, OUTPUT.read_text())
            print("Compiled signing trace program matches the reducer MIR.")
        else:
            program = generate(mir)
            if not OUTPUT.exists() or OUTPUT.read_text() != program:
                OUTPUT.write_text(program)
            print("Generated", OUTPUT.relative_to(ROOT))
    except (Unsupported, OSError) as err:
        parser.exit(1, f"{err}\n")


if __name__ == "__main__":
    main()
