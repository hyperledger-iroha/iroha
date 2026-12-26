#!/usr/bin/env python3
"""Compile the reducer's own-message resends from the pinned rustc MIR.

`CompiledSigningTrace` has three resend stretches whose premise `held` says the
released message is the round's own copy in `Core.mine`: `Seg.resendPrepare`,
`Seg.resendCommit` and `Seg.rebroadcast`. This translator reads, from the
unoptimized dev-profile MIR of `iroha_sumeragi`, the three functions that resend
own votes and timeouts:

* `raise_stage` (votes.rs): the array `[mine.prepare.filter(|_| !has_pqc_of_view()),
  mine.commit]`, built once before the loop, and the `route(&vote)` call for each
  present entry in slot order;
* `retransmit_tick` (timers.rs): for slot 0 and 1 whose retransmit record is due,
  `mine.prepare.filter(|_| !has_pqc_of_view())` or `mine.commit`, read in the
  iteration, and `route(&vote)` if present;
* `rebroadcast` (timers.rs): `mine.timeout.clone().filter(|t| t.view == view)`,
  broadcast as `WireMessage::Timeout` when `timeout_view == Some(view)`. The
  following `replay_prepare` call is checked for position and signer frame.
  Its distinct historical source is modeled in `Sumeragi.PrepareReplay`.

Every normal block of the three functions must equal its reviewed template. The
`Core.mine` field read at each resend source is a placeholder, and the field name is
emitted into `CompiledResendProgram.lean`, so a change of the source changes the
generated text. The closures are pinned (`has_pqc_of_view` negated; timeout view
equal to `Core.view`). `route`, `members_except_me` and `has_pqc_of_view` must reach
no signer-state writer, no writer of the view or the lock, and no `sign_timeout`. So
nothing changes `Core.mine` between the read and the release. `route` releases the
vote it is given (`WireMessage::Vote(*vote)`). The leader's proposal re-sends
(`repush_proposal`, `resend_recorded_proposal`) are listed as outside the model: the
signer abstraction has no proposal event.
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
import sumeragi_view_invariant_mir as view  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledResendProgram.lean"


def require(test, detail):
    if not test:
        raise Unsupported(f"resend MIR: {detail}")


# Every normal block of each resend function. `@MINE@` is the `Core.mine` field read
# at a resend source; the matched index is mapped to its field name.
TEMPLATES = {
    "raise_stage": """
0 _46 = const false; | _4 = copy ((*_1).35: u8); | _3 = Le(copy _2, move _4); | switchInt(move _3) -> [0: bb1, otherwise: bb28];
1 _5 = copy ((*_1).19: bool); | switchInt(move _5) -> [0: bb2, otherwise: bb28];
2 ((*_1).35: u8) = copy _2; | _9 = &(((*_1).40: machine::Mine).@MINE@: std::option::Option<message::Vote>); | _8 = <std::option::Option<Vote> as Clone>::clone(move _9) -> [return: bb3, unwind continue];
3 _11 = &(*_1); | _10 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:507:25: 507:28} { self: move _11 }; | _7 = std::option::Option::<Vote>::filter::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:507:25: 507:28}>(move _8, move _10) -> [return: bb4, unwind continue];
4 _13 = &(((*_1).40: machine::Mine).@MINE@: std::option::Option<message::Vote>); | _12 = <std::option::Option<Vote> as Clone>::clone(move _13) -> [return: bb5, unwind: bb31];
5 _46 = const true; | _6 = [move _7, move _12]; | _15 = &((*_1).64: pacemaker::Pacemaker); | _16 = copy ((*_1).21: u64); | _14 = Pacemaker::t_retx(move _15, move _16) -> [return: bb6, unwind: bb34];
6 _18 = copy (((*_1).2: api::LocalParams).4: u64); | _17 = retransmit_spacing(const 1_u32, copy _14, move _18) -> [return: bb7, unwind: bb34];
7 _46 = const false; | _22 = move _6; | _21 = <[std::option::Option<Vote>; 2] as IntoIterator>::into_iter(move _22) -> [return: bb8, unwind: bb34];
8 _20 = <std::array::IntoIter<std::option::Option<Vote>, 2> as Iterator>::enumerate(move _21) -> [return: bb9, unwind: bb34];
9 _19 = <Enumerate<std::array::IntoIter<std::option::Option<Vote>, 2>> as IntoIterator>::into_iter(move _20) -> [return: bb10, unwind: bb34];
10 _23 = move _19; | goto -> bb11;
11 _25 = &mut _23; | _24 = <Enumerate<std::array::IntoIter<std::option::Option<Vote>, 2>> as Iterator>::next(copy _25) -> [return: bb12, unwind: bb30];
12 _26 = discriminant(_24); | switchInt(move _26) -> [0: bb15, 1: bb14, otherwise: bb13];
13 unreachable;
14 _27 = copy (((_24 as Some).0: (usize, std::option::Option<message::Vote>)).0: usize); | _28 = move (((_24 as Some).0: (usize, std::option::Option<message::Vote>)).1: std::option::Option<message::Vote>); | _30 = discriminant(_28); | switchInt(move _30) -> [1: bb16, 0: bb11, otherwise: bb13];
15 drop(_23) -> [return: bb23, unwind: bb34];
16 _29 = move ((_28 as Some).0: message::Vote); | _32 = &_29; | _31 = votes::<impl Core>::route(copy _1, copy _32) -> [return: bb17, unwind: bb29];
17 _36 = &mut ((*_1).41: [std::option::Option<machine::Retx>; 2]); | _35 = move _36 as &mut [std::option::Option<machine::Retx>] (PointerCoercion(Unsize, Implicit)); | _34 = core::slice::<impl [std::option::Option<Retx>]>::get_mut::<usize>(move _35, copy _27) -> [return: bb18, unwind: bb29];
18 _33 = std::option::Option::<&mut std::option::Option<Retx>>::and_then::<&mut Retx, for<'a> fn(&'a mut std::option::Option<Retx>) -> std::option::Option<&'a mut Retx> {std::option::Option::<Retx>::as_mut}>(move _34, std::option::Option::<Retx>::as_mut) -> [return: bb19, unwind: bb29];
19 _37 = discriminant(_33); | switchInt(move _37) -> [1: bb20, 0: bb22, otherwise: bb13];
20 _38 = move ((_33 as Some).0: &mut machine::Retx); | _40 = copy ((*_1).12: u64); | _39 = core::num::<impl u64>::saturating_add(move _40, copy _17) -> [return: bb21, unwind: bb29];
21 ((*_38).0: u64) = move _39; | ((*_38).1: u32) = const 1_u32; | goto -> bb22;
22 drop(_29) -> [return: bb11, unwind: bb30];
23 _41 = copy ((*_1).20: u64); | _42 = proposal::<impl Core>::try_prepare(copy _1) -> [return: bb24, unwind: bb34];
24 _44 = &(*_1); | _43 = Core::same_height(move _44, copy _41) -> [return: bb25, unwind: bb34];
25 switchInt(move _43) -> [0: bb27, otherwise: bb26];
26 _45 = votes::<impl Core>::try_commit(copy _1) -> [return: bb35, unwind: bb34];
27 _46 = const false; | goto -> bb28;
28 return;
35 goto -> bb27;
""",
    "retransmit_tick": """
0 _3 = &((*_1).64: pacemaker::Pacemaker); | _4 = copy ((*_1).21: u64); | _2 = Pacemaker::t_retx(move _3, move _4) -> [return: bb1, unwind continue];
1 _5 = copy (((*_1).2: api::LocalParams).4: u64); | _7 = std::ops::Range::<usize> { start: const 0_usize, end: const 2_usize }; | _6 = <std::ops::Range<usize> as IntoIterator>::into_iter(move _7) -> [return: bb2, unwind continue];
2 _8 = move _6; | goto -> bb3;
3 _10 = &mut _8; | _9 = <std::ops::Range<usize> as Iterator>::next(copy _10) -> [return: bb4, unwind continue];
4 _11 = discriminant(_9); | switchInt(move _11) -> [0: bb7, 1: bb6, otherwise: bb5];
5 unreachable;
6 _12 = copy ((_9 as Some).0: usize); | _14 = Lt(copy _12, const 2_usize); | assert(move _14, "index out of bounds: the length is {} but the index is {}", const 2_usize, copy _12) -> [success: bb8, unwind continue];
7 return;
8 _15 = discriminant(((*_1).41: [std::option::Option<machine::Retx>; 2])[_12]); | switchInt(move _15) -> [1: bb9, 0: bb3, otherwise: bb5];
9 _13 = copy ((((*_1).41: [std::option::Option<machine::Retx>; 2])[_12] as Some).0: machine::Retx); | _17 = copy ((*_1).12: u64); | _18 = copy (_13.0: u64); | _16 = Lt(move _17, move _18); | switchInt(move _16) -> [0: bb10, otherwise: bb3];
10 _20 = Eq(copy _12, const 0_usize); | switchInt(move _20) -> [0: bb12, otherwise: bb11];
11 _22 = &(((*_1).40: machine::Mine).@MINE@: std::option::Option<message::Vote>); | _21 = <std::option::Option<Vote> as Clone>::clone(move _22) -> [return: bb13, unwind continue];
12 _25 = &(((*_1).40: machine::Mine).@MINE@: std::option::Option<message::Vote>); | _19 = <std::option::Option<Vote> as Clone>::clone(move _25) -> [return: bb14, unwind continue];
13 _24 = &(*_1); | _23 = {closure@crates/iroha_sumeragi/src/machine/timers.rs:154:29: 154:32} { self: move _24 }; | _19 = std::option::Option::<Vote>::filter::<{closure@crates/iroha_sumeragi/src/machine/timers.rs:154:29: 154:32}>(move _21, move _23) -> [return: bb14, unwind continue];
14 _29 = discriminant(_19); | switchInt(move _29) -> [1: bb17, 0: bb15, otherwise: bb5];
15 _26 = std::option::Option::<Retx>::None; | _27 = Lt(copy _12, const 2_usize); | assert(move _27, "index out of bounds: the length is {} but the index is {}", const 2_usize, copy _12) -> [success: bb16, unwind continue];
16 ((*_1).41: [std::option::Option<machine::Retx>; 2])[_12] = move _26; | goto -> bb3;
17 _28 = move ((_19 as Some).0: message::Vote); | _31 = &_28; | _30 = votes::<impl Core>::route(copy _1, copy _31) -> [return: bb18, unwind: bb23];
18 _33 = copy (_13.1: u32); | _32 = core::num::<impl u32>::saturating_add(move _33, const 1_u32) -> [return: bb19, unwind: bb23];
19 (_13.1: u32) = move _32; | _35 = copy ((*_1).12: u64); | _37 = copy (_13.1: u32); | _36 = retransmit_spacing(move _37, copy _2, copy _5) -> [return: bb20, unwind: bb23];
20 _34 = core::num::<impl u64>::saturating_add(move _35, move _36) -> [return: bb21, unwind: bb23];
21 (_13.0: u64) = move _34; | _39 = copy _13; | _38 = std::option::Option::<Retx>::Some(move _39); | _40 = Lt(copy _12, const 2_usize); | assert(move _40, "index out of bounds: the length is {} but the index is {}", const 2_usize, copy _12) -> [success: bb22, unwind: bb23];
22 ((*_1).41: [std::option::Option<machine::Retx>; 2])[_12] = move _38; | drop(_28) -> [return: bb3, unwind continue];
""",
    "rebroadcast": """
0 _54 = const false; | _53 = const false; | _52 = const false; | _2 = copy ((*_1).12: u64); | ((*_1).69: u64) = move _2; | _3 = copy ((*_1).19: bool); | switchInt(move _3) -> [0: bb1, otherwise: bb34];
1 _4 = copy ((*_1).20: u64); | _5 = votes::<impl Core>::retry_certificates(copy _1) -> [return: bb2, unwind continue];
2 _7 = &(*_1); | _6 = Core::same_height(move _7, copy _4) -> [return: bb3, unwind continue];
3 switchInt(move _6) -> [0: bb34, otherwise: bb4];
4 _9 = &(((*_1).40: machine::Mine).0: std::option::Option<message::Proposal>); | _8 = std::option::Option::<message::Proposal>::is_none(move _9) -> [return: bb5, unwind continue];
5 switchInt(move _8) -> [0: bb7, otherwise: bb6];
6 _10 = propose::<impl Core>::resend_recorded_proposal(copy _1) -> [return: bb7, unwind continue];
7 _11 = proposal::<impl Core>::try_prepare(copy _1) -> [return: bb8, unwind continue];
8 _13 = &(*_1); | _12 = Core::same_height(move _13, copy _4) -> [return: bb9, unwind continue];
9 switchInt(move _12) -> [0: bb34, otherwise: bb10];
10 _14 = votes::<impl Core>::try_commit(copy _1) -> [return: bb11, unwind continue];
11 _16 = &(*_1); | _15 = Core::same_height(move _16, copy _4) -> [return: bb12, unwind continue];
12 switchInt(move _15) -> [0: bb34, otherwise: bb13];
13 _19 = &(((*_1).40: machine::Mine).3: std::option::Option<message::TimeoutVote>); | _18 = std::option::Option::<TimeoutVote>::as_ref(move _19) -> [return: bb14, unwind continue];
14 _21 = &((*_1).21: u64); | _20 = {closure@crates/iroha_sumeragi/src/machine/timers.rs:214:29: 214:38} { self: move _21 }; | _17 = std::option::Option::<&TimeoutVote>::is_none_or::<{closure@crates/iroha_sumeragi/src/machine/timers.rs:214:29: 214:38}>(move _18, move _20) -> [return: bb15, unwind continue];
15 _23 = &((*_1).33: std::option::Option<u64>); | _26 = copy ((*_1).21: u64); | _25 = std::option::Option::<u64>::Some(move _26); | _24 = &_25; | _22 = <std::option::Option<u64> as PartialEq>::eq(move _23, move _24) -> [return: bb16, unwind continue];
16 switchInt(move _22) -> [0: bb19, otherwise: bb17];
17 switchInt(copy _17) -> [0: bb19, otherwise: bb18];
18 _28 = copy ((*_1).21: u64); | _27 = timeout::<impl Core>::sign_timeout(copy _1, move _28) -> [return: bb19, unwind continue];
19 _30 = &(*_1); | _29 = Core::same_height(move _30, copy _4) -> [return: bb20, unwind continue];
20 switchInt(move _29) -> [0: bb34, otherwise: bb21];
21 _33 = &(((*_1).40: machine::Mine).@MINE@: std::option::Option<message::TimeoutVote>); | _32 = <std::option::Option<TimeoutVote> as Clone>::clone(move _33) -> [return: bb22, unwind continue];
22 _35 = &((*_1).21: u64); | _34 = {closure@crates/iroha_sumeragi/src/machine/timers.rs:230:21: 230:30} { self: move _35 }; | _31 = std::option::Option::<TimeoutVote>::filter::<{closure@crates/iroha_sumeragi/src/machine/timers.rs:230:21: 230:30}>(move _32, move _34) -> [return: bb23, unwind continue];
23 _52 = const true; | _37 = &((*_1).33: std::option::Option<u64>); | _40 = copy ((*_1).21: u64); | _39 = std::option::Option::<u64>::Some(move _40); | _38 = &_39; | _36 = <std::option::Option<u64> as PartialEq>::eq(move _37, move _38) -> [return: bb24, unwind: bb44];
24 switchInt(move _36) -> [0: bb30, otherwise: bb25];
25 _41 = discriminant(_31); | switchInt(move _41) -> [1: bb26, 0: bb30, otherwise: bb45];
26 _52 = const false; | _54 = const true; | _42 = move ((_31 as Some).0: message::TimeoutVote); | _44 = &(*_1); | _43 = Core::members_except_me(move _44) -> [return: bb27, unwind: bb41];
27 _53 = const true; | _46 = move _43; | _54 = const false; | _49 = move _42; | _48 = Box::<TimeoutVote>::new(move _49) -> [return: bb28, unwind: bb39];
28 _47 = WireMessage::Timeout(move _48); | _53 = const false; | _45 = Core::broadcast(copy _1, move _46, move _47) -> [return: bb29, unwind: bb39];
29 _53 = const false; | _54 = const false; | goto -> bb30;
30 _50 = prepare_replay::<impl Core>::replay_prepare(copy _1) -> [return: bb31, unwind: bb44];
31 _51 = timers::<impl Core>::repush_proposal(copy _1) -> [return: bb32, unwind: bb44];
32 _55 = discriminant(_31); | switchInt(move _55) -> [1: bb36, 0: bb33, otherwise: bb45];
33 _52 = const false; | goto -> bb34;
34 return;
36 switchInt(copy _52) -> [0: bb33, otherwise: bb37];
37 drop(((_31 as Some).0: message::TimeoutVote)) -> [return: bb33, unwind continue];
45 unreachable;
""",
}

# Sources whose field is emitted: (function, block, local).
SOURCES = {
    "raise_stage": [(2, "_9"), (4, "_13")],
    "retransmit_tick": [(11, "_22"), (12, "_25")],
    "rebroadcast": [(21, "_33")],
}

# Closure bodies (normal blocks) of the resend filters.
HAS_PQC_NEGATED = {
    0: ["_4 = no_retag copy (_1.0: &machine::Core);",
        "_3 = Core::has_pqc_of_view(copy _4) -> [return: bb1, unwind continue];"],
    1: ["_0 = Not(move _3);", "return;"],
}
SAME_VIEW = {0: ["_3 = copy ((*_2).3: u64);", "_5 = no_retag copy (_1.0: &u64);", "_4 = copy (*_5);",
                 "_0 = Eq(move _3, move _4);", "return;"]}
CLOSURES = {
    "raise_stage::{closure#0}": HAS_PQC_NEGATED,
    "retransmit_tick::{closure#0}": HAS_PQC_NEGATED,
    "rebroadcast::{closure#1}": SAME_VIEW,
}

# Callees between a resend source and its release: none may change `Core.mine`.
PURE = ("route", "members_except_me", "has_pqc_of_view", "replay_prepare")
UNSAFE = view.SIGNER_WRITERS | {"sign_timeout", "on_qc", "on_verified_tc", "commit_height"}

# The leader's proposal re-sends, outside the signer model (no proposal event).
PROPOSAL_RESENDS = {"repush_proposal": {"send"}, "resend_recorded_proposal": {"send_proposal", "signer"}}


def _match(name, blocks, template, mine):
    """Require every normal block to equal its template; return {(bb, local): field}."""
    expected = {}
    for line in template.strip().splitlines():
        label, _, operations = line.partition(" ")
        expected[int(label)] = operations.split(" | ")
    normal = {bb for bb, (clean, _) in blocks.items() if not clean}
    require(normal == expected.keys(), f"{name} normal blocks {sorted(normal ^ expected.keys())}")
    found = {}
    for bb, wanted in expected.items():
        rows = blocks[bb][1]
        require(len(rows) == len(wanted), f"{name} bb{bb} instruction count")
        for row, want in zip(rows, wanted, strict=True):
            if "@MINE@" in want:
                pattern = re.escape(want).replace("@MINE@", r"(\d+)")
                m = re.fullmatch(pattern, row)
                require(m, f"{name} bb{bb}: {row}")
                require(int(m[1]) in mine, f"{name} bb{bb}: Mine field {m[1]}")
                found[(bb, row.split(" = ", 1)[0])] = mine[int(m[1])]
            else:
                require(row == want, f"{name} bb{bb}: {row}")
    return found


@lru_cache(maxsize=2)
def checked(mir):
    reader.check_vote_clone(mir)
    trace.frame(mir)  # route's callers, the release constructors and the writer families
    mine = {i: f for f, i in signing.fields(mir, "Mine").items()}
    require(mine == {0: "proposal", 1: "prepare", 2: "commit", 3: "timeout"}, "Mine layout")
    require(signing.fields(mir, "TimeoutVote").get("view") == 3, "TimeoutVote layout")
    info = view.graph(mir)
    fields = {}
    for f, template in TEMPLATES.items():
        require(f in info, f"missing {f}")
        got = _match(f, info[f][1], template, mine)
        require(sorted(got) == sorted(SOURCES[f]), f"{f} sources {sorted(got)}")
        fields[f] = [got[k] for k in SOURCES[f]]
    for name, body in CLOSURES.items():
        require(name in info, f"missing {name}")
        blocks = info[name][1]
        normal = {bb: rows for bb, (clean, rows) in blocks.items() if not clean}
        require(normal == body, f"{name} body")
    for f in PURE:
        hit = view.reach(mir, f) & UNSAFE
        require(not hit, f"{f} reaches {sorted(hit)}")
    for f, callees in PROPOSAL_RESENDS.items():
        direct = {g for g in info[f][2] if "::{closure#" not in g}
        require(direct == callees, f"{f} callees {sorted(direct)}")
    require(not (view.reach(mir, "repush_proposal") & UNSAFE), "repush_proposal reaches a signer writer")
    return fields


def generate(mir):
    fields = checked(mir)
    r0, r1 = fields["raise_stage"]
    t0, t1 = fields["retransmit_tick"]
    (b0,) = fields["rebroadcast"]
    return f"""-- Generated by scripts/formal/sumeragi_resend_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.SigningRefinement

/-! # Compiled own-message resends

Normal-return projections of `raise_stage`, `retransmit_tick` and `rebroadcast`. The
arguments are named by the `Core.mine` field each source reads in the MIR. `hasPqc` is
`has_pqc_of_view()`. `route` releases the vote it is given, and nothing between the read
and the release changes `Core.mine`. -/
namespace Sumeragi.CompiledResendProgram

open SigningRefinement (View)

/-- Retransmit slots: 0 is the own Prepare, 1 the own Commit. -/
inductive Slot where
  | prepare | commit
  deriving DecidableEq, Repr

/-- `raise_stage` bb2–bb14: the votes routed, in slot order. -/
def raiseResends {{V : Type}} (prepare commit : Option V) (hasPqc : Bool) : List (Slot × V) :=
  [(Slot.prepare, {r0}.filter fun _ => !hasPqc), (Slot.commit, {r1})].filterMap
    fun p => p.2.map fun v => (p.1, v)

/-- `retransmit_tick` bb8–bb16: the votes routed, in slot order. `due` is the retransmit
record test (present and `now ≥ next`). -/
def retransmitResends {{V : Type}} (due : Slot → Bool) (prepare commit : Option V) (hasPqc : Bool) :
    List (Slot × V) :=
  [Slot.prepare, Slot.commit].filterMap fun s =>
    if due s then
      (match s with
       | .prepare => {t0}.filter fun _ => !hasPqc
       | .commit => {t1}).map fun v => (s, v)
    else none

/-- `rebroadcast` bb21–bb28: the timeout broadcast. `sameView` is the closure
`|t| t.view == view` (timers.rs:227). -/
def rebroadcastSend {{T : Type}} (timeout : Option T) (sameView : T → Bool) (timeoutView : Option View)
    (view : View) : Option T :=
  if timeoutView == some view then {b0}.filter sameView else none

/-- The leader's proposal re-sends, outside the signer model, with their direct `Core` callees. -/
def proposalResends : List (String × List String) :=
  [{", ".join(f'("{f}", {view._strings(sorted(c))})' for f, c in sorted(PROPOSAL_RESENDS.items()))}]

end Sumeragi.CompiledResendProgram
"""


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled resends match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
