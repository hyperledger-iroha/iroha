#!/usr/bin/env python3
"""Compile `restore_round`'s writes of the restored signer state and view from the pinned MIR.

`CompiledRestoreViewProgram.lean` gives, for the record `restore_round` moves into
`Core.safety`, the values it writes to `Core.view`, `Core.high_pqc` and
`Core.timeout_view`, the own Prepare it re-signs through `record_vote` and the own
Timeout it rebuilds through `build_timeout`. The checks read the unoptimized
dev-profile MIR of `iroha_sumeragi`:

* the record argument `_2` is only read (shared borrows of it or of its fields,
  copies of its fields, one drop on the early return) until the single
  `move _2` that `self.safety = Some(record)` stores, so every read before that
  store reads the stored record;
* `Core.view` is written once, `self.view = view`, where `view` is the single
  result of `SafetyRecord::resume_view(&record)`, on the taken edge of a
  comparison of `view` with a fresh read of `Core.view` (emitted: `viewAfter`);
* `Core.high_pqc` is loaned once, to `clone_from(&record.lock)`; `Core.timeout_view`
  is written once, from `SafetyRecord::timeout_view(&record)`; `Core.mine.timeout`
  is loaned once, to `clone_from` of the `and_then` that rebuilds the recorded
  timeout through `build_timeout(me, t.view, t.high_pqc)` (emitted: `buildArgs`);
* the recorded Prepare is kept by `record.prepare.filter(|v| v.view == view)`
  (emitted: `prepareKept`) and re-signed only when `prepare_signature.is_some()`,
  by `record_vote(me, VoteKind::Prepare, (v.block_hash, v.result))` (emitted:
  `voteGate`, `votePhase`, `voteValue`);
* the read of `Core.high_pqc`, the view write and its guard, the `timeout_view`
  write and the record reads all dominate the `safety` store, and the `safety`
  store dominates the `record_vote` call; between the view write and that call
  the only `Core` callee is `build_timeout`, which reaches no writer of the view
  or of the signer state (`sumeragi_view_invariant_mir`'s call graph);
* the inventory of `Core` field writes and mutable loans of `restore_round`, its
  `Core` callees and the calls of each closure equal the reviewed sets, and the
  calls after the `safety` store are exactly `record_vote`, `signer_keys` and `want`
  (which reach no writer of the view or the signer state, emitted: `postFrame`) and
  `propose`, `pool_insert`, `timeout_insert` and `try_commit` (steps of the post-restart
  trace, emitted: `postSteps`).

Any other shape raises `Unsupported`. Storage markers are skipped and cleanup
blocks are checked as ownership glue only (`sumeragi_enter_mir.checked_graph`).

Usage: `--check` (exit 1 when the Lean file is stale), `--write`, `--mir FILE`
for a retained library MIR instead of compiling the reducer.
"""
from __future__ import annotations

import argparse
from functools import lru_cache
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from isi_catalog import ROOT  # noqa: E402
import sumeragi_reducer_mir as reducer  # noqa: E402
from sumeragi_reducer_mir import Unsupported, fields  # noqa: E402
from sumeragi_enter_mir import checked_graph, resume_view_program  # noqa: E402
import sumeragi_view_invariant_mir as vi  # noqa: E402

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledRestoreViewProgram.lean"
RESTART = "crates/iroha_sumeragi/src/machine/restart.rs"


def require(test, detail):
    if not test:
        raise Unsupported(f"restore view MIR: {detail}")


# ---------------------------------------------------------------------------
# Layouts read from the MIR (field names, not positions, are what the checks use)

USED = {
    "Core": ("view", "high_pqc", "timeout_view", "safety", "mine", "height", "rnd", "stage", "hint",
             "t_pqc", "resend_recorded", "high_tc", "alternate_tc", "cert_cache"),
    "SafetyRecord": ("lock", "prepare", "prepare_signature", "timeout", "proposal", "high_tc",
                     "alternate_tc", "parent_commit_qc"),
    "RecordedVote": ("view", "block_hash", "result"),
    "RecordedTimeout": ("view", "high_pqc"),
    "Mine": ("timeout",),
}


@lru_cache(maxsize=4)
def layouts(mir):
    out = {}
    for typ, names in USED.items():
        layout = fields(mir, typ)
        require(all(n in layout for n in names), f"{typ} layout {sorted(layout)}")
        out[typ] = layout
    return out


def name_of(lay, typ, index):
    hit = [k for k, v in lay[typ].items() if v == index]
    require(len(hit) == 1, f"{typ} field {index}")
    return hit[0]


# ---------------------------------------------------------------------------
# Items

HEADER = re.compile(r"^fn restart::<impl at " + re.escape(RESTART) +
                    r":[\d: ]+>::(restore_round(?:::\{closure#\d+\})?)\(([^\n]*)\) -> (.+) \{$", re.M)

TOP_SIGNATURE = ("_1: &mut Core, _2: SafetyRecord", "()")


@lru_cache(maxsize=4)
def items(mir):
    """`restore_round` and its closures: name -> (closure token, normal blocks)."""
    found = {}
    for hit in HEADER.finditer(mir):
        name, args, ret = hit.groups()
        require(name not in found, f"duplicate {name}")
        end = mir.find("\n}", hit.end())
        require(end > hit.end(), f"unterminated {name}")
        text = mir[hit.start():end + 2]
        checked_graph(text)  # ownership-glue cleanup blocks, valid targets, no unreachable block
        if name == "restore_round":
            require((args, ret) == TOP_SIGNATURE, f"restore_round signature {args} -> {ret}")
            token = None
        else:
            m = re.match(r"_1: (?:&mut )?(\{closure@[^}]+\})", args)
            require(m, f"{name} closure argument")
            token = m[1]
        found[name] = (token, args, ret)
    require("restore_round" in found, "restore_round missing")
    info = vi.graph(mir)
    out = {}
    for name, (token, args, ret) in found.items():
        require(name in info, f"{name} not in the Core call graph")
        _, blocks, callees = info[name]
        normal = {bb: rows for bb, (cleanup, rows) in blocks.items() if not cleanup}
        out[name] = (token, args, ret, normal, callees)
    return out


def closure_named(mir, token):
    hits = [n for n, v in items(mir).items() if v[0] == token]
    require(len(hits) == 1, f"closure {token}")
    return hits[0]


# ---------------------------------------------------------------------------
# Row helpers over restore_round's normal blocks

def rows_of(blocks):
    return [(bb, i, row) for bb in sorted(blocks) for i, row in enumerate(blocks[bb])]


def defs(blocks, local):
    return [(bb, i, row) for bb, i, row in rows_of(blocks) if row.startswith(local + " = ")]


def single_def(blocks, local, pattern, what):
    found = defs(blocks, local)
    require(len(found) == 1, f"{what}: {local} assigned {len(found)} times")
    bb, i, row = found[0]
    m = re.fullmatch(re.escape(local) + r" = " + pattern, row)
    require(m, f"{what}: {row}")
    return bb, i, m


def successors(blocks, bb):
    term = blocks[bb][-1]
    if m := re.fullmatch(r"goto -> bb(\d+);", term):
        return [int(m[1])]
    if term in ("return;", "unreachable;"):
        return []
    targets = re.findall(r"(?:return|success|otherwise|\d+): bb(\d+)", term)
    return [int(t) for t in targets if int(t) in blocks]


def dominators(blocks):
    nodes = sorted(blocks)
    preds = {n: set() for n in nodes}
    for n in nodes:
        for s in successors(blocks, n):
            preds[s].add(n)
    dom = {n: set(nodes) for n in nodes}
    dom[0] = {0}
    changed = True
    while changed:
        changed = False
        for n in nodes:
            if n == 0:
                continue
            new = set(nodes)
            for p in preds[n]:
                new &= dom[p]
            new |= {n}
            if not preds[n]:
                new = {n}
            if new != dom[n]:
                dom[n] = new
                changed = True
    return dom, preds


def reachable(blocks, start, avoid=frozenset()):
    seen, todo = {start}, [start]
    while todo:
        b = todo.pop()
        for s in successors(blocks, b):
            if s not in seen and s not in avoid:
                seen.add(s)
                todo.append(s)
    return seen


CORE_W = re.compile(r"\(\(\*_1\)\.(\d+): [^()]*(?:<[^;]*>)?\) = (.+);")
CORE_W2 = re.compile(r"\(\(\(\*_1\)\.(\d+): [\w:]+\)\.(\d+): .+\) = (.+);")
CORE_LOAN = re.compile(r"(_\d+) = &mut \(\(\*_1\)\.(\d+): .+\);")
CORE_LOAN2 = re.compile(r"(_\d+) = &mut \(\(\(\*_1\)\.(\d+): [\w:]+\)\.(\d+): .+\);")


def core_effects(lay, blocks):
    """Every direct write and mutable loan of a Core field: [(kind, path, bb, row)]."""
    out = []
    for bb, _, row in rows_of(blocks):
        require(not re.search(r"\bas \*mut\b|&raw mut", row), f"raw mutable pointer bb{bb}: {row}")
        if m := CORE_W2.fullmatch(row):
            out.append(("write", (name_of(lay, "Core", int(m[1])), int(m[2])), bb, row))
        elif m := CORE_W.fullmatch(row):
            out.append(("write", (name_of(lay, "Core", int(m[1])),), bb, row))
        elif m := CORE_LOAN2.fullmatch(row):
            out.append(("loan", (name_of(lay, "Core", int(m[2])), int(m[3])), bb, row))
        elif m := CORE_LOAN.fullmatch(row):
            out.append(("loan", (name_of(lay, "Core", int(m[2])),), bb, row))
        else:
            require(not re.match(r"\(+\*_1\)", row), f"unclassified Core place bb{bb}: {row}")
            require(not re.search(r"&mut \(+\*_1\)", row), f"unclassified Core loan bb{bb}: {row}")
    return out


# Every direct write and mutable loan of a Core field in restore_round's normal blocks.
EFFECTS = {
    ("loan", ("cert_cache",)): 1,
    ("loan", ("high_pqc",)): 1,
    ("loan", ("high_tc",)): 1,
    ("loan", ("alternate_tc",)): 1,
    ("write", ("timeout_view",)): 1,
    ("write", ("view",)): 1,
    ("write", ("rnd",)): 1,
    ("write", ("stage",)): 2,
    ("write", ("t_pqc",)): 1,
    ("write", ("safety",)): 1,
    ("loan", ("mine", 3)): 1,
    ("write", ("resend_recorded",)): 1,
}

# Core methods and closures restore_round calls (the call graph's edges).
CALLEES = {"cache_cert_qc", "halt", "pool_insert", "propose", "record_matches_tip", "same_height",
           "signer", "signer_keys", "timeout_insert", "try_commit", "want"}

# Calls of each closure, by role.
CLOSURE_CALLS = {
    "lockFilter": [],
    "setB": ["Round::in_set_b"],
    "build": ["timeout::<impl Core>::build_timeout"],
    "prepareFilter": [],
    "proposalFilter": [],
    "vote": ["std::option::Option::<IndividualWire>::is_some", "votes::<impl Core>::record_vote",
             "std::vec::Vec::<types::PublicKey>::new", "machine::sync::<impl Core>::want"],
    "voteLive": ["Core::same_height"],
    "timeoutLive": ["Core::same_height"],
}

# Functions whose reach from a call between the view write and `record_vote` would break
# `Core.view` or the signer state at that call.
VIEW_OR_SIGNER = vi.SIGNER_WRITERS | vi.HAZARDS
# Calls after the `safety` store that must reach no writer of the view or the signer state.
POST_FRAME = frozenset({"signer_keys", "want"})
# Calls after the `safety` store that are steps of the post-restart trace.
POST_STEPS = frozenset({"propose", "pool_insert", "timeout_insert", "try_commit"})


def own_closures(text):
    """The `restore_round` closures named in a call (other closures own no `Core` reference)."""
    return re.findall(r"\{closure@" + re.escape(RESTART) + r":[^}]+\}", text)


def calls_in(blocks):
    out = []
    for bb in sorted(blocks):
        call = vi.trace._call(blocks[bb][-1])
        if call:
            out.append((bb, call[0], call[1]))
    return out


# ---------------------------------------------------------------------------
# The checks

_REL = {"Eq": "==", "Ne": "!=", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def lean_cmp(rel, a, b):
    op = _REL[rel]
    return f"({a} {op} {b})" if op in ("==", "!=") else f"(decide ({a} {op} {b}))"


@lru_cache(maxsize=4)
def checked(mir):
    lay = layouts(mir)
    core = lambda f: lay["Core"][f]  # noqa: E731
    rec = lambda f: lay["SafetyRecord"][f]  # noqa: E731
    its = items(mir)
    _, _, _, blocks, callees = its["restore_round"]

    # --- inventory -------------------------------------------------------------
    effects = core_effects(lay, blocks)
    counted = {}
    for kind, path, _, _ in effects:
        counted[(kind, path)] = counted.get((kind, path), 0) + 1
    require(counted == EFFECTS, f"Core writes and loans {sorted(set(counted.items()) ^ set(EFFECTS.items()))}")
    direct = {c for c in callees if "::{closure#" not in c}
    require(direct == CALLEES, f"restore_round Core callees {sorted(direct ^ CALLEES)}")

    # --- the record argument is only read until it is moved into Core.safety ----
    moves = []
    for bb, i, row in rows_of(blocks):
        for occ in re.finditer(r"(?<![\w.])_2\b", row):
            before = row[:occ.start()]
            after = row[occ.end():]
            if re.search(r"&\($", before) and re.match(r"\.\d+: [^;]+\)", after):
                continue  # &(_2.k: T)
            if re.search(r"copy \($", before) and re.match(r"\.\d+: [^;]+\)", after):
                continue  # copy (_2.k: T)
            if before.endswith("&") and not before.endswith("mut &") and re.match(r";$", after):
                continue  # &_2
            if row == "drop(_2) -> [return: bb%d, unwind continue];" % successors(blocks, bb)[0]:
                continue
            if re.fullmatch(r"_\d+ = move _2;", row):
                moves.append((bb, i, row))
                continue
            raise Unsupported(f"restore view MIR: record use bb{bb}: {row}")
    require(len(moves) == 1, f"record moved {len(moves)} times")
    mbb, mi, mrow = moves[0]
    moved = mrow.split(" = ")[0]
    rows = blocks[mbb]
    require(mi + 1 < len(rows) and re.fullmatch(
        r"(_\d+) = std::option::Option::<SafetyRecord>::Some\(move " + moved + r"\);", rows[mi + 1]),
        f"record move bb{mbb}")
    some = rows[mi + 1].split(" = ")[0]
    stores = [(bb, row) for kind, path, bb, row in effects if path == ("safety",)]
    (sbb, srow), = stores
    require(srow == f"((*_1).{core('safety')}: std::option::Option<safety::SafetyRecord>) = move {some};",
            f"safety store {srow}")
    require(defs(blocks, some) == [(mbb, mi + 1, rows[mi + 1])], "safety store value assigned once")

    # --- resume_view and the view write -----------------------------------------
    (vbb, vrow), = [(bb, row) for kind, path, bb, row in effects if path == ("view",)]
    m = re.fullmatch(rf"\(\(\*_1\)\.{core('view')}: u64\) = copy (_\d+);", vrow)
    require(m, f"view write {vrow}")
    resumed = m[1]
    rbb, _, rm = single_def(blocks, resumed, r"SafetyRecord::resume_view\(move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];",
                            "resume_view")
    single_def(blocks, rm[1], r"&_2;", "resume_view argument")
    dom, preds = dominators(blocks)
    require(len(preds[vbb]) == 1, f"view write bb{vbb} predecessors {sorted(preds[vbb])}")
    gbb, = preds[vbb]
    guard = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: bb(\d+), otherwise: bb(\d+)\];", blocks[gbb][-1])
    require(guard and int(guard[3]) == vbb and int(guard[2]) != vbb, f"view guard bb{gbb}")
    cmp_rows = [r for r in blocks[gbb][:-1] if r.startswith(guard[1] + " = ")]
    require(len(cmp_rows) == 1, "view guard comparison")
    cm = re.fullmatch(guard[1] + r" = (Eq|Ne|Gt|Ge|Lt|Le)\((copy|move) (_\d+), (copy|move) (_\d+)\);", cmp_rows[0])
    require(cm, f"view comparison {cmp_rows[0]}")
    fresh = [r for r in blocks[gbb][:-1] if re.fullmatch(rf"_\d+ = copy \(\(\*_1\)\.{core('view')}: u64\);", r)]
    require(len(fresh) == 1, "view guard reads Core.view once")
    old = fresh[0].split(" = ")[0]
    order = [cm[3], cm[5]]
    require(sorted(order) == sorted([resumed, old]), f"view comparison operands {order}")
    names = {resumed: "resumed r", old: "u64 old"}
    view_rel = lean_cmp(cm[1], names[cm[3]], names[cm[5]])
    # Nothing between the fresh read and the comparison writes the view.
    require(blocks[gbb].index(fresh[0]) < blocks[gbb].index(cmp_rows[0]), "view read precedes comparison")

    # --- high_pqc <- record.lock ------------------------------------------------
    (hbb, hrow), = [(bb, row) for kind, path, bb, row in effects if path == ("high_pqc",)]
    loan = hrow.split(" = ")[0]
    clones = [r for r in blocks[hbb] if f"clone_from(move {loan}, " in r]
    require(len(clones) == 1, "high_pqc loan used once")
    cl = re.fullmatch(r"_\d+ = <std::option::Option<Qc> as Clone>::clone_from\(move " + loan +
                      r", copy (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", clones[0])
    require(cl, f"high_pqc clone {clones[0]}")
    _, _, src = single_def(blocks, cl[1], r"&\(_2\.(\d+): std::option::Option<message::Qc>\);", "high_pqc source")
    high_field = name_of(lay, "SafetyRecord", int(src[1]))
    require(high_field == "lock", f"high_pqc source record.{high_field}")

    # Both restored TC slots are cloned from the same field of the authenticated
    # record, before the safety store. Check operands including the extra Box.
    for field, inner, owner in (("high_tc", "TimeoutCert", "message::TimeoutCert"),
                                ("alternate_tc", "Box<TimeoutCert>", "std::boxed::Box<message::TimeoutCert>")):
        (bb, write), = [(b, r) for _, path, b, r in effects if path == (field,)]
        require(bb in dom[sbb], f"{field} clone must dominate safety store")
        target = write.split(" = ")[0]
        require(write == f"{target} = &mut ((*_1).{core(field)}: std::option::Option<{owner}>);",
                f"{field} clone target")
        match = re.fullmatch(
            rf"_\d+ = <std::option::Option<{inner}> as Clone>::clone_from\(move {target}, copy (_\d+)\) "
            r"-> \[return: bb\d+, unwind: bb\d+\];", blocks[bb][-1])
        require(match, f"{field} clone call")
        source = f"{match[1]} = &(_2.{rec(field)}: std::option::Option<{owner}>);"
        require(blocks[bb][:-1] == [write, source], f"{field} clone source")

    # --- timeout_view <- record.timeout_view() -----------------------------------
    (tbb, trow), = [(bb, row) for kind, path, bb, row in effects if path == ("timeout_view",)]
    tm = re.fullmatch(rf"\(\(\*_1\)\.{core('timeout_view')}: std::option::Option<u64>\) = move (_\d+);", trow)
    require(tm, f"timeout_view write {trow}")
    _, _, tv = single_def(blocks, tm[1], r"SafetyRecord::timeout_view\(move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];",
                          "timeout_view")
    single_def(blocks, tv[1], r"&_2;", "timeout_view argument")

    # --- the recorded timeout is rebuilt by build_timeout --------------------------
    (obb, orow), = [(bb, row) for kind, path, bb, row in effects if path == ("mine", 3)]
    require(orow.endswith(f"&mut (((*_1).{core('mine')}: machine::Mine).{lay['Mine']['timeout']}: "
                          "std::option::Option<message::TimeoutVote>);"), f"mine.timeout loan {orow}")
    mloan = orow.split(" = ")[0]
    mclone = [r for r in blocks[obb] if f"clone_from(move {mloan}, " in r]
    require(len(mclone) == 1, "mine.timeout loan used once")
    mc = re.fullmatch(r"_\d+ = <std::option::Option<TimeoutVote> as Clone>::clone_from\(move " + mloan +
                      r", copy (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", mclone[0])
    require(mc, f"mine.timeout clone {mclone[0]}")
    _, _, built_ref = single_def(blocks, mc[1], r"&(_\d+);", "built timeout reference")
    built = built_ref[1]
    bbb, _, bt = single_def(
        blocks, built, r"std::option::Option::<RecordedTimeout>::and_then::<TimeoutVote, (\{closure@[^}]+\})>"
        r"\(move (_\d+), move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", "timeout rebuild")
    _, _, tclone = single_def(blocks, bt[2], r"<std::option::Option<RecordedTimeout> as Clone>::clone\(move (_\d+)\) "
                              r"-> \[return: bb\d+, unwind: bb\d+\];", "recorded timeout clone")
    _, _, tsrc = single_def(blocks, tclone[1], r"&\(_2\.(\d+): std::option::Option<safety::RecordedTimeout>\);",
                            "recorded timeout source")
    require(name_of(lay, "SafetyRecord", int(tsrc[1])) == "timeout", "rebuilt timeout is not record.timeout")
    _, _, tenv = single_def(blocks, bt[3], re.escape(bt[1]) + r" \{ self: copy _1, me: move (_\d+) \};",
                            "build closure environment")
    single_def(blocks, tenv[1], r"&_8;", "build closure signer")
    build_args = build_closure(mir, lay, closure_named(mir, bt[1]))

    # --- the recorded Prepare: kept, gated and re-signed ----------------------------
    kept = [(bb, i, row) for bb, i, row in rows_of(blocks)
            if re.search(r"= std::option::Option::<RecordedVote>::filter::<", row)]
    require(len(kept) == 1, "prepare filter")
    kbb, _, krow = kept[0]
    km = re.fullmatch(r"(_\d+) = std::option::Option::<RecordedVote>::filter::<(\{closure@[^}]+\})>"
                      r"\(move (_\d+), move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", krow)
    require(km, f"prepare filter {krow}")
    _, _, psrc = single_def(blocks, km[3], r"copy \(_2\.(\d+): std::option::Option<safety::RecordedVote>\);",
                            "prepare source")
    require(name_of(lay, "SafetyRecord", int(psrc[1])) == "prepare", "kept prepare is not record.prepare")
    _, _, penv = single_def(blocks, km[4], re.escape(km[2]) + r" \{ view: move (_\d+) \};", "prepare filter environment")
    single_def(blocks, penv[1], "&" + resumed + ";", "prepare filter view")
    prepare_rel = filter_closure(mir, lay, closure_named(mir, km[2]))

    votes = [(bb, i, row) for bb, i, row in rows_of(blocks)
             if re.search(r"= std::option::Option::<RecordedVote>::and_then::<Vote, ", row)]
    require(len(votes) == 1, "record_vote and_then")
    vcbb, _, vcrow = votes[0]
    vm = re.fullmatch(r"(_\d+) = std::option::Option::<RecordedVote>::and_then::<Vote, (\{closure@[^}]+\})>"
                      r"\(copy " + km[1] + r", move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", vcrow)
    require(vm, f"record_vote and_then {vcrow}")
    _, _, venv = single_def(blocks, vm[3], re.escape(vm[2]) +
                            r" \{ signed_prepare: move (_\d+), self: copy _1, me: move (_\d+) \};",
                            "record_vote closure environment")
    _, _, sref = single_def(blocks, venv[1], r"&(_\d+);", "signed_prepare reference")
    reducer.check_signature_clones(mir)
    clone_bb, _, clone = single_def(
        blocks, sref[1], r"<std::option::Option<IndividualWire> as Clone>::clone\(move (_\d+)\) "
        r"-> \[return: bb\d+, unwind: bb\d+\];", "signed_prepare clone")
    _, _, ssrc = single_def(
        blocks, clone[1], r"&\(_2\.(\d+): std::option::Option<types::signatures::IndividualWire>\);",
        "signed_prepare source")
    require(name_of(lay, "SafetyRecord", int(ssrc[1])) == "prepare_signature",
            "record_vote gate is not record.prepare_signature")
    single_def(blocks, venv[2], r"&_8;", "record_vote closure signer")
    kind, value = vote_closure(mir, lay, closure_named(mir, vm[2]))

    # --- order: the restoration writes dominate the safety store, which dominates record_vote ---
    for label, b in (("resume_view", rbb), ("high_pqc", hbb), ("timeout_view", tbb), ("view guard", gbb),
                     ("prepare filter", kbb), ("timeout rebuild", bbb), ("signed_prepare clone", clone_bb)):
        require(b in dom[sbb], f"{label} bb{b} does not dominate the safety store bb{sbb}")
    require(sbb in dom[obb] and obb in dom[vcbb] and sbb in dom[vcbb],
            "safety store, mine.timeout and record_vote are not in order")
    # `me` is the signer `Core::signer()` returned; it is copied once.
    _, _, me = single_def(blocks, "_8", r"copy \(\((_\d+) as Some\)\.0: machine::Me\);", "signer")
    single_def(blocks, me[1], r"Core::signer\(move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", "signer call")
    # From the view guard to the record_vote call (both edges of the guard): no other view
    # write, and the only Core callee (directly or in a closure) is build_timeout.
    between = (reachable(blocks, gbb, avoid=frozenset({vcbb})) | {gbb}) - {vcbb}
    back = {b for b in blocks if vcbb in reachable(blocks, b)}
    region = between & back
    for b in region - {vbb}:
        require(not any(r.startswith(f"((*_1).{core('view')}: ") for r in blocks[b]),
                f"view written again at bb{b}")
    called = set()
    for bb, fn, args in calls_in({b: blocks[b] for b in region}):
        if m := vi.CORE_METHOD.fullmatch(fn):
            called.add(m[1])
        for tok in own_closures(fn + args):
            called |= {c for c in items(mir)[closure_named(mir, tok)][4]}
    require(called <= {"build_timeout"}, f"Core calls between the view write and record_vote {sorted(called)}")
    # Before the safety store: Core callees reach no writer of the view or the signer state, so
    # `Core.mine` is still the value `enter_height` left when the restoration writes run.
    before = {b for b in blocks if b in dom[sbb]} | region
    called_before = set()
    for bb, fn, args in calls_in({b: blocks[b] for b in before}):
        if m := vi.CORE_METHOD.fullmatch(fn):
            called_before.add(m[1])
        for tok in own_closures(fn + args):
            called_before |= {c for c in items(mir)[closure_named(mir, tok)][4] if "::{closure#" not in c}
    for f in sorted(called_before):
        hit = vi.reach(mir, f) & VIEW_OR_SIGNER
        require(not hit, f"{f} (before record_vote) reaches {sorted(hit)}")

    # --- closures: every call is reviewed -------------------------------------------
    roles = {bt[1]: "build", km[2]: "prepareFilter", vm[2]: "vote"}
    for name, (token, args, ret, cblocks, _) in its.items():
        if token is None:
            continue
        if token not in roles:
            roles[token] = closure_role(name, args, cblocks)
        got = [fn for _, fn, _ in calls_in(cblocks)]
        require(got == CLOSURE_CALLS[roles[token]], f"{name} calls {got}")
    require(sorted(roles.values()) == sorted(CLOSURE_CALLS), f"closure roles {sorted(roles.values())}")

    # --- calls after the safety store -------------------------------------------------
    post = set()
    for bb, fn, args in calls_in(blocks):
        if bb != sbb and sbb in dom[bb]:
            if m := vi.CORE_METHOD.fullmatch(fn):
                post.add(m[1])
            for tok in own_closures(fn + args):
                post |= {c for c in items(mir)[closure_named(mir, tok)][4] if "::{closure#" not in c}
    post -= {"same_height"}
    # The calls after the restoration writes: the re-sign itself, two calls that reach no
    # writer of the view or the signer state, and the four reducer steps of the post-restart
    # trace (`RestartSigning.sigBoundary`).
    require(post == POST_FRAME | POST_STEPS | {"record_vote"}, f"calls after the safety store {sorted(post)}")
    for f in sorted(POST_FRAME):
        hit = vi.reach(mir, f) & VIEW_OR_SIGNER
        require(not hit, f"{f} (after the safety store) reaches {sorted(hit)}")

    # --- SafetyRecord::resume_view still reads the lock view (CompiledEnter.resumeView) ---
    resume = resume_view_program(mir)
    require("def resumeView (proposal prepare timeout lock highTc : Option UInt64) : UInt64 :=" in resume
            and "[proposal, prepare, timeout, lock, " in resume, "resume_view no longer reads the lock view")

    return {"view_rel": view_rel, "prepare_rel": prepare_rel, "kind": kind, "value": value,
            "build": build_args, "frame": sorted(POST_FRAME), "steps": sorted(POST_STEPS),
            "high": high_field}


def closure_role(name, args, blocks):
    if args.endswith("_2: &&Qc"):
        return "lockFilter"
    if args.endswith("_2: u32"):
        return "setB"
    if args.endswith("_2: &RecordedProposal"):
        return "proposalFilter"
    if args.endswith("_2: &Vote"):
        return "voteLive"
    if args.endswith("_2: &TimeoutVote"):
        return "timeoutLive"
    raise Unsupported(f"restore view MIR: unknown closure {name}({args})")


def build_closure(mir, lay, name):
    _, args, ret, blocks, _ = items(mir)[name]
    require(args.endswith("_2: RecordedTimeout") and ret == "std::option::Option<TimeoutVote>", f"{name} signature")
    require(sorted(blocks) == [0, 1] and blocks[1] == ["return;"], f"{name} blocks")
    rows = blocks[0]
    require(len(rows) == 6, f"{name} rows")
    require(rows[0] == "_6 = no_retag copy (_1.0: &mut machine::Core);", f"{name}: {rows[0]}")
    require(rows[1] == "_7 = no_retag copy (_1.1: &machine::Me);", f"{name}: {rows[1]}")
    require(rows[2] == "_3 = copy (*_7);", f"{name}: {rows[2]}")
    w = re.fullmatch(r"_4 = copy \(_2\.(\d+): u64\);", rows[3])
    q = re.fullmatch(r"_5 = move \(_2\.(\d+): std::option::Option<message::Qc>\);", rows[4])
    require(w and q, f"{name} arguments {rows[3]} {rows[4]}")
    require(rows[5] == "_0 = timeout::<impl Core>::build_timeout(copy _6, move _3, move _4, move _5) "
                      "-> [return: bb1, unwind continue];", f"{name}: {rows[5]}")
    fields_ = {"view": "t.1", "high_pqc": "t.2"}
    return (fields_[name_of(lay, "RecordedTimeout", int(w[1]))],
            fields_[name_of(lay, "RecordedTimeout", int(q[1]))])


def filter_closure(mir, lay, name):
    _, args, ret, blocks, _ = items(mir)[name]
    require(args.endswith("_2: &RecordedVote") and ret == "bool", f"{name} signature")
    require(sorted(blocks) == [0], f"{name} blocks")
    rows = blocks[0]
    require(len(rows) == 5 and rows[-1] == "return;", f"{name} rows")
    v = re.fullmatch(r"_3 = copy \(\(\*_2\)\.(\d+): u64\);", rows[0])
    require(v and name_of(lay, "RecordedVote", int(v[1])) == "view", f"{name}: {rows[0]}")
    require(rows[1] == "_5 = no_retag copy (_1.0: &u64);" and rows[2] == "_4 = copy (*_5);", f"{name} capture")
    m = re.fullmatch(r"_0 = (Eq|Ne|Gt|Ge|Lt|Le)\(move (_3|_4), move (_3|_4)\);", rows[3])
    require(m and m[2] != m[3], f"{name}: {rows[3]}")
    names = {"_3": "v.view", "_4": "resumed r"}
    return lean_cmp(m[1], names[m[2]], names[m[3]])


def vote_closure(mir, lay, name):
    _, args, ret, blocks, _ = items(mir)[name]
    require(args.endswith("_2: RecordedVote") and ret == "std::option::Option<Vote>", f"{name} signature")
    require(sorted(blocks) == [0, 1, 2, 3, 4, 5, 6], f"{name} blocks")
    require(blocks[0] == ["_13 = no_retag copy (_1.0: &std::option::Option<types::signatures::IndividualWire>);",
                          "_3 = std::option::Option::<IndividualWire>::is_some(copy _13) -> [return: bb1, unwind continue];"],
            f"{name} gate")
    require(blocks[1] == ["switchInt(move _3) -> [0: bb3, otherwise: bb2];"], f"{name} branch")
    rows = blocks[2]
    require(len(rows) == 8, f"{name} bb2 rows")
    require(rows[0] == "_14 = no_retag copy (_1.1: &mut machine::Core);"
            and rows[1] == "_15 = no_retag copy (_1.2: &machine::Me);" and rows[2] == "_4 = copy (*_15);",
            f"{name} captures")
    k = re.fullmatch(r"_5 = VoteKind::(Prepare|Commit);", rows[3])
    a = re.fullmatch(r"_7 = copy \(_2\.(\d+): types::Hash32\);", rows[4])
    b = re.fullmatch(r"_8 = copy \(_2\.(\d+): types::Hash32\);", rows[5])
    require(k and a and b, f"{name} arguments")
    require(rows[6] == "_6 = (move _7, move _8);", f"{name}: {rows[6]}")
    require(rows[7] == "_0 = votes::<impl Core>::record_vote(copy _14, move _4, move _5, move _6) "
                      "-> [return: bb6, unwind continue];", f"{name}: {rows[7]}")
    lean = {"block_hash": "v.value.blockHash", "result": "v.value.result"}
    first = name_of(lay, "RecordedVote", int(a[1]))
    second = name_of(lay, "RecordedVote", int(b[1]))
    require(first in lean and second in lean, f"{name} value fields {first} {second}")
    # The unsigned branch only asks for the body and returns None.
    require(blocks[3][-1] == "_12 = std::vec::Vec::<types::PublicKey>::new() -> [return: bb4, unwind continue];"
            and blocks[4] == ["_9 = machine::sync::<impl Core>::want(copy _16, move _10, move _11, move _12) "
                              "-> [return: bb5, unwind continue];"]
            and blocks[5] == ["_0 = std::option::Option::<Vote>::None;", "goto -> bb6;"]
            and blocks[6] == ["return;"], f"{name} unsigned branch")
    for row in blocks[3][:-1]:
        require(re.fullmatch(r"_1[0167] = (?:no_retag copy \(_1\.1: &mut machine::Core\)|copy \(_2\.1: types::Hash32\)|"
                             r"copy \(\(\*_17\)\.\d+: u64\));", row), f"{name} unsigned branch: {row}")
    return k[1].lower(), f"⟨{lean[first]}, {lean[second]}⟩"


# ---------------------------------------------------------------------------
# Generation

def generate(mir):
    c = checked(mir)
    frame = ", ".join(f'"{p}"' for p in c["frame"])
    steps = ", ".join(f'"{p}"' for p in c["steps"])
    w, q = c["build"]
    return f"""-- Generated by scripts/formal/sumeragi_restore_view_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledEnterProgram
import Sumeragi.CompiledSigningProgram

/-! # `restore_round`'s writes of the restored signer state and view

Normal-return projections of `Core::restore_round` (machine/restart.rs) for the record it
moves into `Core.safety`. The record argument is only read before that move, so every
read below reads the stored record. Views are `SigningRefinement.View` (`u64`). Read from
the MIR: the view comparison, the source of `high_pqc`, the prepare filter, the
`record_vote` arguments and the `build_timeout` arguments. -/
namespace Sumeragi.CompiledRestoreView

open SigningRefinement (View)

/-- The fields of the record `restore_round` reads: the proposal view, the Prepare
reservation (`view`, `block_hash`, `result`) and its signature, the recorded timeout
(`view`, `high_pqc`), the lock and the TC view. -/
structure Rec where
  proposal : Option UInt64
  prepare : Option PrepareReservation.Vote
  signature : Option Nat
  timeout : Option (View × Option CommitSelection.Candidate)
  lock : Option CommitSelection.Candidate
  highTc : Option UInt64

/-- A view as the `u64` it is. -/
def u64 (v : View) : UInt64 := UInt64.ofNat v.val

/-- A `u64` as a view. -/
def toView (x : UInt64) : View := ⟨x.toNat, x.toNat_lt⟩

/-- `let view = record.resume_view()`: `SafetyRecord::resume_view` (`CompiledEnter.resumeView`,
generated from its MIR) over the `view` field of each entry. -/
def resumed (r : Rec) : UInt64 :=
  CompiledEnter.resumeView r.proposal (r.prepare.map (·.view)) (r.timeout.map fun t => u64 t.1)
    (r.lock.map fun q => u64 q.view) r.highTc

/-- `self.high_pqc.clone_from(&record.{c["high"]})`. -/
def highAfter (r : Rec) : Option CommitSelection.Candidate := r.{c["high"]}

/-- `self.timeout_view = record.timeout_view()` (`CompiledEnter.timeoutView`). -/
def timeoutViewAfter (r : Rec) : Option View := r.timeout.map (·.1)

/-- `if view > self.view {{ self.view = view }}`: `Core.view` after the write. `old` is the
fresh read of `Core.view` that the guard compares. -/
def viewAfter (old : View) (r : Rec) : View :=
  if {c["view_rel"]} then toView (resumed r) else old

/-- `record.prepare.filter(|v| v.view == view)` with the resumed `view`. -/
def prepareKept (r : Rec) : Option PrepareReservation.Vote :=
  r.prepare.filter fun v => {c["prepare_rel"]}

/-- The re-sign gate: `signed_prepare.is_some()` with `signed_prepare = record.prepare_signature`. -/
def voteGate (r : Rec) : Bool := r.signature.isSome

/-- The `kind` argument of `record_vote` at the re-sign. -/
def votePhase : CompiledSigningProgram.Phase := .{c["kind"]}

/-- The `(block_hash, result)` argument of `record_vote` for the kept reservation `v`. -/
def voteValue (v : PrepareReservation.Vote) : Value := {c["value"]}

/-- The `(w, high_pqc)` arguments of `build_timeout` for the recorded timeout `t`. -/
def buildArgs (t : View × Option CommitSelection.Candidate) : View × Option CommitSelection.Candidate :=
  ({w}, {q})

/-- `record.timeout.clone().and_then(|t| self.build_timeout(me, t.view, t.high_pqc))`, with
`build` the normal return of `build_timeout` for its two value arguments. -/
def builtTimeout {{α : Type}} (r : Rec) (build : View → Option CommitSelection.Candidate → Option α) : Option α :=
  r.timeout.bind fun t => build (buildArgs t).1 (buildArgs t).2

/-- The `Core` methods `restore_round` calls after the `safety` store (directly or in a
closure) other than `same_height` and the re-sign `record_vote`: these reach no writer of
the view or of the signer state. -/
def postFrame : List String := [{frame}]

/-- The remaining such calls: steps of the post-restart trace (`RestartSigning.sigBoundary`). -/
def postSteps : List String := [{steps}]

end Sumeragi.CompiledRestoreView
"""


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="exit 1 if the generated Lean file is stale")
    mode.add_argument("--write", action="store_true", help="rewrite the generated Lean file")
    parser.add_argument("--mir", type=Path, help="retained iroha_sumeragi library MIR")
    args = parser.parse_args(argv)
    try:
        mir = args.mir.read_text(encoding="utf-8") if args.mir else reducer.compile_mir()
        text = generate(mir)
    except Unsupported as error:
        print(error, file=sys.stderr)
        return 1
    if args.write:
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != text:
            OUTPUT.write_text(text, encoding="utf-8")
        return 0
    if args.check:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else ""
        if current != text:
            print(f"{OUTPUT} is stale", file=sys.stderr)
            return 1
        print("compiled restore view matches reducer MIR")
        return 0
    sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
