#!/usr/bin/env python3
"""Compile the values the timeout pool's own and restored insertions carry from the pinned rustc MIR.

`Core::timeout_insert` is called by `sign_timeout` with the vote `build_timeout` returned and by
`restore_round` with the vote `build_timeout` rebuilt from the record's `RecordedTimeout`
(`sumeragi_timeout_pool_mir.INSERT_CALLERS`). The signing program
(`CompiledSigningProgram.timeoutCarry`, `buildTimeoutNormal`) models these calls over the trace
carriers (candidates, `BuiltTimeoutVote`); the pool (`CompiledTimeoutPoolProgram`) holds the
`TimeoutVote` itself. This translator checks, against the retained or freshly compiled reducer
MIR, the value flow from the reads of one call to the `TimeoutVote` handed to `timeout_insert`:

* `sign_timeout(w)`: the reservation `self.safety.as_ref().and_then(|r| r.timeout.as_ref())
  .filter(|t| t.view == w).cloned()` (the comparison is read from closure #1), the carried QC
  `reserved.map_or_else(|| self.high_pqc.clone(), |t| t.high_pqc).filter(|_| ..)` (the
  constant of closure #6 is read), the record write `RecordedTimeout { view: w, high_pqc:
  carried.clone() }` through `self.safety.as_mut()`, the call `build_timeout(me, w, carried)`
  and the payload of its `Some` moved unchanged into `timeout_insert`;
* `build_timeout(me, w, carried)`: the `TimeoutVote` aggregate of the normal return (the
  instance, the epoch identity, the height read after `Core::sign`, `view: w`, `high_pqc:
  carried`, `signer: me.index`, the signature `sign(..)?` returned) and the `None` return when
  `sign` fails;
* `restore_round(record)`: `record.timeout.clone().and_then(|t| self.build_timeout(me, t.view,
  t.high_pqc))`, then `.filter(|_| self.same_height(h0))`, its payload handed to
  `timeout_insert`; the record parameter is never written or mutably borrowed.

Each local on these paths has exactly one assignment in its function (normal and cleanup
blocks), the exact reviewed right-hand side, and no mutable or raw borrow, projected write,
`Deinit` or `SetDiscriminant`; a payload block is entered only through the `Some`/`Continue`
arm of the switch on its discriminant; the closures' complete bodies are exact. The complete
tiles of `sign_timeout`, its closures and `build_timeout` are also checked by
`sumeragi_signing_mir`, and the `restore_round` blocks, closures and `timeout_insert` callers by
`sumeragi_timeout_pool_mir` (both reused, not copied).

Trusted: rustc's initialization check (a local is read only after its assignment on every
path; none of these functions loops), `discriminant` is the variant index (`Option::Some` 1,
`ControlFlow::Continue` 0), the standard `Option` combinators (`as_ref`, `as_mut`, `and_then`,
`filter`, `cloned`, `map_or_else`, `Try::branch`), derived `Clone` of `RecordedTimeout`, `Qc` and
`Option` is the identity on the modelled fields, a closure's capture fields are numbered in
the order its aggregate lists them, and `cfg.epoch.id` is the `EpochId` field of the boxed
`EpochConfig` the tile reads.

Generated: `formal/lean/Sumeragi/CompiledTimeoutLinkProgram.lean`.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_signing_mir as signing  # noqa: E402
import sumeragi_timeout_pool_mir as timeout_pool  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledTimeoutLinkProgram.lean"
MACHINE = common.MACHINE


def require(test, detail):
    if not test:
        raise Unsupported(f"timeout link MIR: {detail}")


# ---------------------------------------------------------------------------
# Layouts

LAYOUTS = {
    "Core": {"instance": 3, "height": 20, "cfg": 22, "safety": 32, "high_pqc": 56},
    "SafetyRecord": {"timeout": 9},
    "RecordedTimeout": {"view": 0, "high_pqc": 1, "load": 2},
    "TimeoutVote": {"instance": 0, "epoch": 1, "height": 2, "view": 3, "high_pqc": 4, "signer": 5, "sig": 6,
                    "load": 7},
    "Me": {"slot": 0, "index": 1},
    "HeightConfig": {"epoch": 0},
    "EpochId": {"epoch": 0, "context": 1},
}


def _layouts(mir):
    for typ, expected in LAYOUTS.items():
        actual = reader.fields(mir, typ)
        require(all(actual.get(k) == v for k, v in expected.items()), f"changed {typ} field layout")
    require(len(reader.fields(mir, "TimeoutVote")) == len(LAYOUTS["TimeoutVote"]), "TimeoutVote fields")
    require(len(reader.fields(mir, "RecordedTimeout")) == len(LAYOUTS["RecordedTimeout"]), "RecordedTimeout fields")


# ---------------------------------------------------------------------------
# Reading functions

def _graph(body, name):
    """Every block (normal and cleanup) of a function body: label -> (cleanup, rows)."""
    out, label = {}, None
    for line in body.splitlines():
        if m := re.fullmatch(r"    (bb\d+)( \(cleanup\))?: \{", line):
            require(m[1] not in out, f"{name}: duplicate {m[1]}")
            label = m[1]
            out[label] = (bool(m[2]), [])
        elif line == "    }":
            label = None
        elif label is not None:
            require(re.fullmatch(r"        \S.*;", line), f"{name} {label}: {line}")
            if not re.fullmatch(r"        Storage(?:Live|Dead)\(_\d+\);", line):
                out[label][1].append(line.strip())
    require("bb0" in out and all(rows for _, rows in out.values()), f"{name}: blocks")
    return out


def _shorten(mir, text):
    """Closure types as `{closure owner::{closure#N}}`, `std::option::Option` as `O`."""
    names = common.closures(mir)

    def closure(m):
        require(m[1] in names, f"unnamed closure {m[1]}")
        return "{closure " + names[m[1]] + "}"

    return re.sub(r"\bstd::option::Option\b", "O", re.sub(r"\{closure@([^}]+)\}", closure, text))


def _function(mir, path, name, params=None):
    _, ps, ret, body = common.find(mir, MACHINE + path, name, params)
    graph = {label: (clean, [_shorten(mir, row) for row in rows])
             for label, (clean, rows) in _graph(body, name).items()}
    return _shorten(mir, ps), _shorten(mir, ret), graph


_ASSIGN = re.compile(r"(_\d+) = (.+?)(?: -> \[[^\]]*\])?;")


def _assignments(graph):
    out = {}
    for label, (_, rows) in graph.items():
        for row in rows:
            if m := _ASSIGN.fullmatch(row):
                out.setdefault(m[1], []).append((label, m[2]))
    return out


def _sealed(what, graph, local, through=False):
    """No mutable or raw borrow of `local`, no `Deinit`/`SetDiscriminant`; no write through a
    projection of it unless `through` (a `&mut` whose target is the reviewed write)."""
    for _, rows in graph.values():
        for row in rows:
            require(not re.search(rf"&(?:raw )?mut \(*\*?{local}\b|&raw const \(*\*?{local}\b", row),
                    f"{what}: {local} borrowed mutably: {row}")
            require(not re.match(rf"(?:Deinit\(|discriminant\(){local}\)", row), f"{what}: {local} reset: {row}")
            require(through or not re.match(rf"\(+\*?{local}\b", row), f"{what}: write through {local}: {row}")


def _flow(what, graph, chain, through=()):
    """Each local of `chain` has exactly one assignment, by its reviewed right-hand side, and is sealed."""
    defs = _assignments(graph)
    where = {}
    for local, rhs in chain.items():
        found = defs.get(local, [])
        require(len(found) == 1, f"{what}: {local} has {len(found)} assignments")
        require(found[0][1] == rhs, f"{what}: {local} = {found[0][1]}")
        _sealed(what, graph, local, local in through)
        where[local] = found[0][0]
    return where


def _parameters(what, graph, locals_):
    defs = _assignments(graph)
    for local in locals_:
        require(local not in defs, f"{what}: parameter {local} assigned")
        _sealed(what, graph, local)


def _entered(what, graph, label, disc, arm):
    """Block `label` is entered only through arm `arm` of `switchInt(move disc)`."""
    edges = [row for _, rows in graph.values() for row in rows if re.search(rf"\b{label}\b", row)]
    require(len(edges) == 1, f"{what}: {label} entered by {len(edges)} edges")
    m = re.fullmatch(rf"switchInt\(move {disc}\) -> \[(.+)\];", edges[0])
    require(m, f"{what}: {label} entered by {edges[0]}")
    arms = dict(a.split(": ", 1) for a in m[1].split(", "))
    require(arms.get(arm) == label, f"{what}: {label} is not arm {arm} of {disc}")


def _read(text, pattern, what, choices):
    hits = list(re.finditer(pattern, text))
    require(len(hits) == 1, f"site {what}")
    value = hits[0][1]
    require(value in choices, f"{what} = {value}")
    return text[:hits[0].start(1)] + "@" + what + text[hits[0].end(1):], value


def _render_closure(params, ret, graph):
    return "\n".join([f"({params}) -> {ret}"] + [f"{label}: " + " | ".join(rows)
                                                for label, (_, rows) in graph.items()])


# ---------------------------------------------------------------------------
# The reviewed flows

SIGN = ("timeout.rs", "sign_timeout", "_1: &mut Core, _2: u64")
BUILD = ("timeout.rs", "build_timeout",
         "_1: &mut Core, _2: Me, _3: u64, _4: std::option::Option<Qc>, _5: types::Bitmap")
RESTORE = ("restart.rs", "restore_round", "_1: &mut Core, _2: SafetyRecord")
SIGN_CLOSURE = "{closure sign_timeout::{closure#%d}}"
RESTORE_CLOSURE = "{closure restore_round::{closure#%d}}"


def _sign_chain():
    core = LAYOUTS["Core"]
    l0, l1, l4, l5, l6 = (SIGN_CLOSURE % n for n in (0, 1, 4, 5, 6))
    return {
        "_5": "&(*_1)",
        "_4": "Core::signer(move _5)",
        "_6": "discriminant(_4)",
        "_3": "copy ((_4 as Some).0: machine::Me)",
        "_11": f"&((*_1).{core['safety']}: O<safety::SafetyRecord>)",
        "_10": "O::<SafetyRecord>::as_ref(move _11)",
        "_9": f"O::<&SafetyRecord>::and_then::<&RecordedTimeout, {l0}>(move _10, const ZeroSized: {l0})",
        "_13": "&_2",
        "_12": f"{l1} {{ w: move _13 }}",
        "_8": f"O::<&RecordedTimeout>::filter::<{l1}>(move _9, move _12)",
        "_7": "O::<&RecordedTimeout>::cloned(move _8)",
        "_35": "move _7",
        "_37": "&(*_1)",
        "_36": f"{l4} {{ self: move _37 }}",
        "_39": "&(*_1)",
        "_38": f"{l5} {{ self: move _39 }}",
        "_34": f"O::<RecordedTimeout>::map_or_else::<(O<Qc>, types::Bitmap), {l4}, {l5}>(move _35, move _36, move _38)",
        "_32": "move (_34.0: O<message::Qc>)",
        "_33": "move (_34.1: types::Bitmap)",
        "_41": "move _32",
        "_40": f"O::<Qc>::filter::<{l6}>(move _41, const ZeroSized: {l6})",
        "_43": f"&mut ((*_1).{core['safety']}: O<safety::SafetyRecord>)",
        "_42": "O::<SafetyRecord>::as_mut(move _43)",
        "_44": "discriminant(_42)",
        "_45": "move ((_42 as Some).0: &mut safety::SafetyRecord)",
        "_49": "&_40",
        "_48": "<O<Qc> as Clone>::clone(move _49)",
        "_51": "&_33",
        "_50": "<types::Bitmap as Clone>::clone(move _51)",
        "_47": "RecordedTimeout { view: copy _2, high_pqc: move _48, load: move _50 }",
        "_46": "O::<RecordedTimeout>::Some(move _47)",
        "_55": "move _40",
        "_56": "move _33",
        "_54": "timeout::<impl Core>::build_timeout(copy _1, copy _3, copy _2, move _55, move _56)",
        "_57": "discriminant(_54)",
        "_53": "move ((_54 as Some).0: message::TimeoutVote)",
        "_70": "move _53",
        "_69": "timeout::<impl Core>::timeout_insert(copy _1, move _70)",
    }


def _build_chain():
    core, cfg, me = LAYOUTS["Core"], LAYOUTS["HeightConfig"], LAYOUTS["Me"]
    return {
        "_14": "<O<Signature> as Try>::branch(move _15)",
        "_21": "discriminant(_14)",
        "_22": "copy ((_14 as Continue).0: types::Signature)",
        "_24": f"copy ((*_1).{core['instance']}: types::Hash32)",
        "_31": f"no_retag copy (((*_1).{core['cfg']}: types::HeightConfig).{cfg['epoch']}: "
               "std::boxed::Box<types::EpochConfig>)",
        "_35": "copy (_31.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute)",
        "_25": "copy ((*_35).1: types::EpochId)",
        "_26": f"copy ((*_1).{core['height']}: u64)",
        "_27": "move _4",
        "_28": f"copy (_2.{me['index']}: u32)",
        "_29": "move _5",
        "_23": "TimeoutVote { instance: move _24, epoch: move _25, height: move _26, view: copy _3, "
               "high_pqc: move _27, signer: move _28, sig: copy _22, load: move _29 }",
    }


def _restore_chain():
    rec = LAYOUTS["SafetyRecord"]
    c2, c7 = RESTORE_CLOSURE % 2, RESTORE_CLOSURE % 7
    return {
        "_8": "copy ((_9 as Some).0: machine::Me)",
        "_67": f"&(_2.{rec['timeout']}: O<safety::RecordedTimeout>)",
        "_66": "<O<RecordedTimeout> as Clone>::clone(move _67)",
        "_69": "&_8",
        "_68": f"{c2} {{ self: copy _1, me: move _69 }}",
        "_65": f"O::<RecordedTimeout>::and_then::<TimeoutVote, {c2}>(move _66, move _68)",
        "_118": "move _65",
        "_120": "&(*_1)",
        "_121": "&_99",
        "_119": f"{c7} {{ self: move _120, h0: move _121 }}",
        "_117": f"O::<TimeoutVote>::filter::<{c7}>(move _118, move _119)",
        "_122": "discriminant(_117)",
        "_123": "move ((_117 as Some).0: message::TimeoutVote)",
        "_124": "timeout::<impl Core>::timeout_insert(copy _1, copy _123)",
    }


def _closures():
    rec_t = LAYOUTS["SafetyRecord"]["timeout"]
    view, high = LAYOUTS["RecordedTimeout"]["view"], LAYOUTS["RecordedTimeout"]["high_pqc"]
    load = LAYOUTS["RecordedTimeout"]["load"]
    core_high = LAYOUTS["Core"]["high_pqc"]
    return {
        ("timeout.rs", "sign_timeout::{closure#0}"): f"""(_1: {SIGN_CLOSURE % 0}, _2: &SafetyRecord) -> O<&RecordedTimeout>
bb0: _3 = &((*_2).{rec_t}: O<safety::RecordedTimeout>); | _0 = O::<RecordedTimeout>::as_ref(move _3) -> [return: bb1, unwind continue];
bb1: return;""",
        ("timeout.rs", "sign_timeout::{closure#1}"): f"""(_1: {SIGN_CLOSURE % 1}, _2: &&RecordedTimeout) -> bool
bb0: _5 = no_retag copy (*_2); | _3 = copy ((*_5).{view}: u64); | _6 = no_retag copy (_1.0: &u64); | _4 = copy (*_6); | _0 = @reserved(move _3, move _4); | return;""",
        ("timeout.rs", "sign_timeout::{closure#4}"): f"""(_1: {SIGN_CLOSURE % 4}) -> (O<Qc>, types::Bitmap)
bb0: _5 = no_retag copy (_1.0: &machine::Core); | _3 = &((*_5).{core_high}: O<message::Qc>); | _2 = <O<Qc> as Clone>::clone(move _3) -> [return: bb1, unwind continue];
bb1: _6 = no_retag copy (_1.0: &machine::Core); | _4 = Core::current_load(copy _6) -> [return: bb2, unwind: bb3];
bb2: _0 = (move _2, move _4); | return;
bb3: drop(_2) -> [return: bb4, unwind terminate(cleanup)];
bb4: resume;""",
        ("timeout.rs", "sign_timeout::{closure#5}"): f"""(_1: {SIGN_CLOSURE % 5}, _2: RecordedTimeout) -> (O<Qc>, types::Bitmap)
bb0: _5 = const false; | _5 = const true; | _5 = const false; | _3 = move (_2.{load}: types::Bitmap); | _4 = move (_2.{high}: O<message::Qc>); | _0 = (move _4, copy _3); | switchInt(copy _5) -> [0: bb1, otherwise: bb2];
bb1: return;
bb2: drop((_2.{load}: types::Bitmap)) -> [return: bb1, unwind continue];""",
        ("timeout.rs", "sign_timeout::{closure#6}"): f"""(_1: {SIGN_CLOSURE % 6}, _2: &Qc) -> bool
bb0: _0 = Not(const @kept); | return;""",
        ("restart.rs", "restore_round::{closure#2}"): f"""(_1: {RESTORE_CLOSURE % 2}, _2: RecordedTimeout) -> O<TimeoutVote>
bb0: _7 = no_retag copy (_1.0: &mut machine::Core); | _8 = no_retag copy (_1.1: &machine::Me); | _3 = copy (*_8); | _4 = copy (_2.{view}: u64); | _5 = move (_2.{high}: O<message::Qc>); | _6 = move (_2.{load}: types::Bitmap); | _0 = timeout::<impl Core>::build_timeout(copy _7, move _3, move _4, move _5, move _6) -> [return: bb1, unwind continue];
bb1: return;""",
        ("restart.rs", "restore_round::{closure#7}"): f"""(_1: {RESTORE_CLOSURE % 7}, _2: &TimeoutVote) -> bool
bb0: _4 = no_retag copy (_1.0: &machine::Core); | _5 = no_retag copy (_1.1: &u64); | _3 = copy (*_5); | _0 = Core::same_height(copy _4, move _3) -> [return: bb1, unwind continue];
bb1: return;""",
    }


OPERATORS = {"reserved": (r"_0 = (Eq|Ne|Lt|Le|Gt|Ge)\(move _3, move _4\)", ("Eq", "Ne", "Lt", "Le", "Gt", "Ge"))}
CONSTANTS = {"kept": (r"_0 = Not\(const (true|false)\)", ("true", "false"))}


def extracted(mir):
    """The checked flows, and the comparison and constant read from the MIR."""
    _layouts(mir)
    # Reused complete checks: the `sign_timeout`/`build_timeout` tiles and the pool's
    # `restore_round` blocks, closures and `timeout_insert` callers.
    signing._ct_checked(mir)
    timeout_pool.generate(mir)
    read = {}
    for (path, name), expected in _closures().items():
        params, ret, graph = _function(mir, path, name)
        actual = _render_closure(params, ret, graph)
        for key, (pattern, choices) in {**OPERATORS, **CONSTANTS}.items():
            if f"@{key}" in expected:
                actual, read[key] = _read(actual, pattern, key, choices)
        require(actual == expected, f"unreviewed {name} MIR")
    # `sign_timeout`: reservation, carried QC, record write, build and insertion.
    _, _, graph = _function(mir, *SIGN)
    where = _flow("sign_timeout", graph, _sign_chain(), through=("_45",))
    _parameters("sign_timeout", graph, ("_2",))
    _entered("sign_timeout", graph, where["_53"], "_57", "1")
    _entered("sign_timeout", graph, where["_45"], "_44", "1")
    _entered("sign_timeout", graph, where["_3"], "_6", "1")
    record = f"((*_45).{LAYOUTS['SafetyRecord']['timeout']}: O<safety::RecordedTimeout>)"
    writes = [row for _, rows in graph.values() for row in rows if row.startswith("((*_45)")]
    require(writes and all(row == f"{record} = move _46;" for row in writes), "sign_timeout: record write")
    inserts = [row for _, rows in graph.values() for row in rows if "::timeout_insert(" in row]
    require(len(inserts) == 1, "sign_timeout: one timeout_insert")
    # `build_timeout`: the vote of the normal return, `None` when `sign` fails.
    _, _, graph = _function(mir, *BUILD)
    where = _flow("build_timeout", graph, _build_chain())
    _parameters("build_timeout", graph, ("_2", "_3", "_4", "_5"))
    _entered("build_timeout", graph, where["_22"], "_21", "0")
    returns = _assignments(graph).get("_0", [])
    require(sorted(rhs for _, rhs in returns) == sorted([
        "<O<TimeoutVote> as FromResidual<O<Infallible>>>::from_residual(const O::<Infallible>::None)",
        "O::<TimeoutVote>::Some(move _23)"]), "build_timeout: return values")
    residual = next(label for label, rhs in returns if "from_residual" in rhs)
    _entered("build_timeout", graph, residual, "_21", "1")
    # `restore_round`: the record's timeout rebuilt, filtered by `same_height(h0)`, inserted.
    _, _, graph = _function(mir, *RESTORE)
    where = _flow("restore_round", graph, _restore_chain())
    _parameters("restore_round", graph, ("_2",))
    _entered("restore_round", graph, where["_123"], "_122", "1")
    inserts = [row for _, rows in graph.values() for row in rows if "::timeout_insert(" in row]
    require(len(inserts) == 1, "restore_round: one timeout_insert")
    return read


LEAN_OPS = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def render(read):
    op = LEAN_OPS[read["reserved"]]
    kept = read["kept"]
    return f"""-- Generated by scripts/formal/sumeragi_timeout_link_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledRecordCheckProgram
import Sumeragi.CompiledFormTcProgram

/-! # Compiled value links of the timeout pool's own and restored insertions

The values one `sign_timeout(w)` call (`crates/iroha_sumeragi/src/machine/timeout.rs`) and one
`restore_round(record)` call (`restart.rs`) hand to `timeout_insert`, over the pool's carrier
(`CompiledFormTcProgram.TimeoutVote`, `CompiledRecordCheck.SafetyRecord`). The checked MIR flow:
every local on the path is assigned once, by the reviewed right-hand side, and never mutably
borrowed or written through; a payload is read only on the `Some` arm of its discriminant.

* `sign_timeout(w)`: `ownReserved` from `Core.safety` at entry, `ownCarried` with `Core.high_pqc`
  and `ownLoad` with `current_load()` where `map_or_else` runs (after `advance_to`),
  `ownRecorded` written into the safety record when there is one, `build_timeout(me, w,
  carried, load)` (`buildVote`), and `timeout_insert(t)` exactly when it returned `Some(t)`
  (`ownInserted`). The recorded and the signed load are the one local the pair's second
  component is moved into.
* `build_timeout(me, w, carried, load)`: `None` when `Core::sign(..)?` fails, else the aggregate
  with `Core.instance`, `cfg.epoch.id` (`EpochId` is `(epoch, epochContext)`) and `Core.height`
  read after `sign`, `view: w`, `high_pqc: carried`, `signer: me.index`, the signature and
  `load`.
* `restore_round(record)`: `restoreInserted` over `record.timeout`; `build` is the observed
  `build_timeout(me, ·, ·)` call and `same` the observed `same_height(h0)`.

Read from the MIR: the reservation test `t.view {op} w` (closure #1 of `sign_timeout`) and the
carried-QC filter `|_| !{kept}` (closure #6). Trusted: the standard `Option` combinators and
derived `Clone` are the identity on the modelled fields. -/
namespace Sumeragi.CompiledTimeoutLinkProgram

open CompiledVerifierProgram (Qc)
open CompiledFormTcProgram (TimeoutVote)
open CompiledRecordCheck (SafetyRecord RecordedTimeout)

/-- `self.safety.as_ref().and_then(|r| r.timeout.as_ref()).filter(|t| t.view == w).cloned()`. -/
def ownReserved (safety : Option SafetyRecord) (w : UInt64) : Option RecordedTimeout :=
  (safety.bind (·.timeout)).filter (fun t => decide (t.view {op} w))

/-- `reserved.map_or_else(|| (self.high_pqc.clone(), ..), |t| (t.high_pqc, ..)).0.filter(|_| ..)`:
the carried QC, with `high` the `Core.high_pqc` that `map_or_else` clones. -/
def ownCarried (reserved : Option RecordedTimeout) (high : Option Qc) : Option Qc :=
  (match reserved with
   | none => high
   | some t => t.highPqc).filter (fun _ => !{kept})

/-- The pair's second component: the reserved record's `load`, else `current_load()`. -/
def ownLoad (reserved : Option RecordedTimeout) (current : List UInt8) : List UInt8 :=
  match reserved with
  | none => current
  | some t => t.load

/-- `RecordedTimeout {{ view: w, high_pqc: carried.clone(), load: load.clone() }}`: the reservation
`sign_timeout` writes through `self.safety.as_mut()`. -/
def ownRecorded (w : UInt64) (carried : Option Qc) (load : List UInt8) : RecordedTimeout :=
  ⟨w, carried, load⟩

/-- `build_timeout(me, w, carried, load)`: `None` when `sign` returned `None`, else `TimeoutVote
{{ instance, epoch, height, view: w, high_pqc: carried, signer: me.index, sig, load }}`. -/
def buildVote (instanceId : VotePreimage.Hash32) (epoch : UInt64) (epochContext : VotePreimage.Hash32)
    (height : UInt64) (index : UInt32) (w : UInt64) (carried : Option Qc) (load : List UInt8)
    (signature : Option Nat) : Option TimeoutVote :=
  match signature with
  | none => none
  | some sig =>
    some {{ instanceId := instanceId, epoch := epoch, epochContext := epochContext, height := height,
            view := w, highPqc := carried, signer := index.toNat, sig := sig, load := load }}

/-- `sign_timeout`'s `timeout_insert(t)`: reached exactly when `build_timeout` returned
`Some(t)`, with that `t` moved unchanged. -/
def ownInserted (built : Option TimeoutVote) : Option TimeoutVote :=
  match built with
  | none => none
  | some t => some t

/-- `restore_round`'s `timeout_insert(t)`: `record.timeout.clone().and_then(|t|
self.build_timeout(me, t.view, t.high_pqc, t.load)).filter(|_| self.same_height(h0))`. -/
def restoreInserted (timeout : Option RecordedTimeout)
    (build : UInt64 → Option Qc → List UInt8 → Option TimeoutVote) (same : Bool) : Option TimeoutVote :=
  (timeout.bind fun t => build t.view t.highPqc t.load).filter (fun _ => same)

end Sumeragi.CompiledTimeoutLinkProgram
"""


def generate(mir):
    return render(extracted(mir))


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled timeout links match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
