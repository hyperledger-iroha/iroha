#!/usr/bin/env python3
"""Compile the reducer's `Core::on_verified_tc` from the pinned rustc MIR.

`on_verified_tc(tc, justify)` (`machine/timeout.rs`) is the TC handler after verification. It
runs, in this order:

1. bb0-bb1, bb3: `tc.view.checked_add(1)`; on `None` (`tc.view = u64::MAX`) it drops `tc` and
   returns before any other effect;
2. bb2, bb4-bb8: `Core.high_tc = Some(tc.clone())` when `high_tc.is_none_or(|x| tc.view > x.view)`;
3. bb10-bb12: `on_qc(qc, PqcVia::Tc)` on `tc.high_pqc`, if it is `Some(qc)`;
4. bb13-bb14: the advance guard `tc.view >= self.view && !self.awaiting`;
5. bb15-bb24: the forward branch, `send(member_key(leader), WireMessage::Tc(tc))` when the
   next view's leader is another member with a key and `justify` is false;
6. bb25: `advance_to(next, true)`.

So a TC of view `u64::MAX` is dropped whole: it stores no `high_tc` and runs no lock step
(spec §6.7 rule 1). This translator checks, against the retained or freshly compiled reducer
MIR:

* the complete normal blocks of `on_verified_tc` and of its closure (the newer-TC test)
  against the reviewed templates of `sumeragi_learn_mir.py` (reused, not copied); the
  newer-TC comparison is read from the MIR;
* the raw rows of bb0-bb3 and bb29-bb64 and of `advance_to`'s guard and view write (bb0-bb2)
  against the
  reviewed templates of `sumeragi_view_invariant_mir.py`, through its `windows` check, which
  also checks that `on_qc` returns on the TC route without a call that could change the view
  or the awaiting flag, and that `my_index`, `member_key` and `send` reach no writer of the
  view, the lock or the awaiting flag, no `sign_timeout`, `on_qc` or `on_verified_tc`;
  the advance guard and the `advance_to` guard are read from the MIR;
* own raw-row pins of the overflow test (bb0: `checked_add` reads `tc.view` of the parameter
  `_2`) and of the high-TC write (bb2, bb4, bb6, bb8): the guard reads `tc.view` of `_2` and
  the store writes `Core.high_tc`; the normalized templates erase which local a field
  projection is taken from;
* that the parameter `_2` is never assigned or mutably borrowed (normal and cleanup blocks);
* that the `Core` callees of `on_verified_tc` are exactly `on_qc`, `my_index`, `member_key`,
  `send` and `advance_to`, and that `Core.high_tc` is written only by `on_verified_tc`,
  `enter_height` and `restore_round` (the learn writer inventory, reused);
* that `on_verified_tc` is called exactly from `check_justify` (`justify = true`), `try_form_tc`
  and `on_tc` (`false`), and that no other reference to it (a function pointer) exists;
* that the reused Lean definitions (`CompiledLearnProgram.newerTc`,
  `CompiledViewInvariantProgram.tcNext` and `advanceView`) carry the comparisons read here.

Generated: `formal/lean/Sumeragi/CompiledVerifiedTcProgram.lean`, the normal-return projection
of one call as its ordered effects. Results of calls and reads of `Core` fields are
observations. Trusted: `u64::checked_add` is `Some` of the sum exactly when the sum is below
`2^64`, the `Option` combinators (`as_ref`, `is_none_or`, `clone`) and derived `Clone` of
`TimeoutCert` and `Qc` have their library semantics, and `discriminant` is the variant index.
Debug-scope and storage markers are skipped; cleanup blocks and unwind edges are not
interpreted.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_learn_mir as learn  # noqa: E402
import sumeragi_view_invariant_mir as view_invariant  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledVerifiedTcProgram.lean"
MACHINE = common.MACHINE
LEARN_LEAN = ROOT / "formal/lean/Sumeragi/CompiledLearnProgram.lean"
VIEW_LEAN = ROOT / "formal/lean/Sumeragi/CompiledViewInvariantProgram.lean"

FN = ("timeout.rs", "on_verified_tc", "_1: &mut Core, _2: TimeoutCert, _3: bool")
CLOSURE = ("timeout.rs", "on_verified_tc::{closure#0}", None)


def require(test, detail):
    if not test:
        raise Unsupported(f"verified TC MIR: {detail}")


# ---------------------------------------------------------------------------
# Layouts

LAYOUTS = {
    "Core": {"awaiting": 19, "view": 21, "topo": 23, "high_pqc": 56, "high_tc": 57},
    "TimeoutCert": {"height": 2, "view": 3, "high_pqc": 6},
}


def _layouts(mir):
    for typ, expected in LAYOUTS.items():
        actual = reader.fields(mir, typ)
        require(all(actual.get(k) == v for k, v in expected.items()), f"changed {typ} field layout")


# ---------------------------------------------------------------------------
# The complete normal blocks (reused templates of `sumeragi_learn_mir.py`)

def _templates(mir):
    """Normalized `on_verified_tc` and closure against learn's templates; the newer-TC operator."""
    body = common.program(mir, MACHINE + FN[0], FN[1], FN[2])
    require(body == learn.LEARN_EXPECTED["onVerifiedTc"],
            "unreviewed on_verified_tc MIR (template of sumeragi_learn_mir.py)")
    closure = common.program(mir, MACHINE + CLOSURE[0], CLOSURE[1], CLOSURE[2])
    owner, pattern, choices = learn.OPERATORS["tcNewer"]
    require(owner == "newerTc", "learn operator owner")
    closure, newer = common.extract(closure, pattern, "tcNewer", choices)
    require(closure == learn.LEARN_EXPECTED["newerTc"],
            "unreviewed on_verified_tc closure MIR (template of sumeragi_learn_mir.py)")
    return newer


# Raw rows the normalized template does not distinguish: (block, position, row). bb0-bb3 and
# bb29-bb64 are also pinned raw by `sumeragi_view_invariant_mir.VERIFIED_TC`.
RAW_ROWS = (
    ("bb0", 5, "_6 = copy (_2.3: u64);"),
    ("bb2", 1, "_10 = &((*_1).57: std::option::Option<message::TimeoutCert>);"),
    ("bb4", 0, "_12 = &(_2.3: u64);"),
    ("bb6", 0, "_14 = &mut ((*_1).57: std::option::Option<message::TimeoutCert>);"),
    ("bb6", 1, "_16 = &_2;"),
    ("bb8", 1, "_18 = &(_2.6: std::option::Option<message::Qc>);"),
    ("bb14", 3, "_26 = &(_21.6: std::option::Option<message::Qc>);"),
    ("bb16", 1, "_30 = &(_2.6: std::option::Option<message::Qc>);"),
    ("bb29", 0, "_37 = &(_2.6: std::option::Option<message::Qc>);"),
)


def _raw_rows(mir):
    full, ps, ret, body = common.find(mir, MACHINE + FN[0], FN[1], FN[2])
    _, normal, _ = common.parse(ps, body, FN[1])
    for label, index, row in RAW_ROWS:
        require(label in normal and len(normal[label]) > index and normal[label][index] == row,
                f"on_verified_tc {label}: expected {row}")


def _unwritten(mir):
    """The TC parameter `_2` is never assigned or mutably borrowed."""
    full, ps, ret, body = common.find(mir, MACHINE + FN[0], FN[1], FN[2])
    pattern = r"&(?:raw )?mut \(?_2\b|^\s*\(?_2(?:\.\d+: [^)]*\))? = |&(?:raw )?mut \(_2\.|Deinit\(_2\b"
    require(not re.search(pattern, body, re.M), "parameter _2 written")


# ---------------------------------------------------------------------------
# Callers, callees and the high-TC writers

CALLERS = (
    ("proposal.rs::check_justify", "check_justify", "const true"),
    ("timeout.rs::try_form_tc", "try_form_tc", "const false"),
    ("timeout.rs::on_tc", "on_tc", "const false"),
)
CALL = re.compile(r"_\d+ = timeout::<impl Core>::on_verified_tc\(copy _1, (?:copy|move) _\d+, const (?:true|false)\)"
                  r" -> \[return: bb\d+, unwind(?: continue|: bb\d+)\];")
CALLEES = {"on_qc", "my_index", "member_key", "send", "advance_to", "remember_alternate",
           "on_verified_tc::{closure#0}", "on_verified_tc::{closure#1}", "on_verified_tc::{closure#2}"}


def callers(mir):
    """Every call of `on_verified_tc` with its `justify` constant; any other reference fails."""
    for full, ps, ret, body in common.functions(mir):
        for line in body.splitlines():
            row = line.strip()
            if "on_verified_tc" in row and not row.startswith(("debug ", "let ", "scope ")):
                require(CALL.fullmatch(row), f"unclassified use of on_verified_tc: {row}")
    rows = [r for r in learn.call_sites(mir) if "| on_verified_tc |" in r]
    expected = [f"{site} | on_verified_tc | {arg}" for site, _, arg in CALLERS]
    require(rows == expected, f"on_verified_tc callers {rows}")
    return rows


def _callees(mir):
    info = view_invariant.graph(mir)
    require("on_verified_tc" in info, "missing on_verified_tc")
    callees = info["on_verified_tc"][2]
    require(callees == CALLEES, f"on_verified_tc callees {sorted(callees)}")


def _high_tc_writers(mir):
    rows = [r for r in learn.writers(mir) if "Core.high_tc" in r]
    expected = [r for r in learn.LEARN_EXPECTED["writers"].splitlines() if "Core.high_tc" in r]
    require(rows == expected, f"Core.high_tc writers {rows}")


# ---------------------------------------------------------------------------
# The reused Lean definitions

def _reused(newer, rel):
    learn_text = LEARN_LEAN.read_text(encoding="utf-8")
    newer_def = ("def newerTc (highTc : Option UInt64) (tcView : UInt64) : Bool :=\n"
                 f"  highTc.all (fun x => decide (tcView {learn.LEAN_OPS[newer]} x))")
    require(newer_def in learn_text, "CompiledLearnProgram.newerTc does not carry the MIR's newer-TC test")
    view_text = VIEW_LEAN.read_text(encoding="utf-8")
    tc_def = ("def tcNext (t view : View) (awaiting : Bool) : Option View :=\n"
              "  if h : t.val + 1 < 2 ^ 64 then\n"
              f"    if {view_invariant._cmp(rel['tc'], 't', 'view')} then (if awaiting then none else some ⟨t.val + 1, h⟩) else none\n"
              "  else none")
    require(tc_def in view_text, "CompiledViewInvariantProgram.tcNext does not carry the MIR's advance guard")
    adv_def = ("def advanceView (view w : View) (awaiting : Bool) : View :=\n"
               f"  if {view_invariant._cmp(rel['advance'], 'w', 'view')} then view else if awaiting then view else w")
    require(adv_def in view_text, "CompiledViewInvariantProgram.advanceView does not carry the MIR's advance_to guard")


def extracted(mir):
    """Every check; the comparisons read from the MIR and the caller rows."""
    _layouts(mir)
    newer = _templates(mir)
    _raw_rows(mir)
    _unwritten(mir)
    rel = view_invariant.windows(mir)
    require(set(view_invariant.TC_WINDOW) == {"my_index", "member_key", "send"}, "forward window")
    _callees(mir)
    _high_tc_writers(mir)
    rows = callers(mir)
    _reused(newer, rel)
    return {"newer": newer, "tc": rel["tc"], "advance": rel["advance"], "callers": rows}


# ---------------------------------------------------------------------------
# Lean

_OPS = {"Eq": "==", "Ne": "!=", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def render(found):
    callers_lean = ", ".join(f'("{name}", {arg.split()[1]})' for _, name, arg in CALLERS)
    window = ", ".join(f'"{f}"' for f in sorted(view_invariant.TC_WINDOW))
    return f"""-- Generated by scripts/formal/sumeragi_verified_tc_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledLearnProgram
import Sumeragi.CompiledViewInvariantProgram
import Sumeragi.CompiledTcVerifierProgram

/-! # Compiled `on_verified_tc`

The normal-return projection of the reviewed MIR of `Core::on_verified_tc(tc, justify)`
(`machine/timeout.rs`) as the ordered effects of one call:

1. bb0–bb1, bb3: `tc.view.checked_add(1)`; on `None` (`tc.view = u64::MAX`) the call drops
   `tc` and returns with no other effect (`finite`);
2. bb2, bb4–bb8: `Core.high_tc = Some(tc.clone())` when `high_tc.is_none_or(|x| tc.view > x.view)`
   (`CompiledLearnProgram.newerTc`; the newer test `{_OPS[found['newer']]}` is read from the MIR);
3. bb10–bb12: `on_qc(qc, PqcVia::Tc)` on `tc.high_pqc`, if it is `Some(qc)`;
4. bb13–bb14: `tc.view ≥ Core.view` and `!Core.awaiting` (the test `{_OPS[found['tc']]}` is read from
   the MIR); with the checked sum this is `CompiledViewInvariantProgram.tcNext`;
5. bb15–bb24: the forward branch, `send(member_key(leader), WireMessage::Tc(tc))` when the next
   view's leader is another member with a key and `justify` is false; `my_index`,
   `member_key` and `send` (`forwardWindow`) write none of the view, the lock, the awaiting
   flag and `Core.high_tc`;
6. bb25: `advance_to(next, true)` (its guard `{_OPS[found['advance']]}` is read from the MIR,
   `CompiledViewInvariantProgram.advanceView`).

`tc` is the parameter `_2`, never assigned or mutably borrowed; each read of `tc.view` (bb0,
bb4, bb13) and `tc.high_pqc` (bb10) is of it. `on_qc` on the TC route returns before any call
that changes the view or the awaiting flag, so `Core.view` and `Core.awaiting` read at bb13
and bb14 are those at entry. Results of calls and reads of `Core` fields are the observations
in `Call`. Trusted: `u64::checked_add` is `Some` of the sum exactly when it is below `2^64`. -/
namespace Sumeragi.CompiledVerifiedTcProgram

open SigningRefinement (View)

/-- Observations of one `on_verified_tc(tc, justify)` call. -/
structure Call where
  tc : CompiledTcVerifierProgram.TimeoutCert
  justify : Bool
  /-- `Core.high_tc` mapped to its view, read at bb2. -/
  highTc : Option UInt64
  /-- `Core.view`, read at bb13. -/
  view : UInt64
  /-- `Core.awaiting`, read at bb14. -/
  awaiting : Bool
  /-- `Some(topo.leader(next)) != my_index()` (bb15–bb18). -/
  otherLeader : Bool
  /-- `member_key(leader)` is `Some` (bb20–bb21). -/
  leaderKey : Bool
  deriving DecidableEq

/-- What one call does, in order. -/
inductive Effect where
  /-- `Core.high_tc = Some(tc.clone())` (bb8). -/
  | storeTc
  /-- `on_qc(qc, PqcVia::Tc)` (bb12). -/
  | onQc (qc : CompiledVerifierProgram.Qc)
  /-- `send(to, WireMessage::Tc(tc))` (bb23). -/
  | send
  /-- `advance_to(w, true)` (bb25). -/
  | advance (w : View)
  deriving DecidableEq

/-- `checked_add(tc.view, 1)` is `Some` (bb0–bb1); on `None` the call returns at bb3. -/
def finite (c : Call) : Bool := decide (c.tc.view.toNat + 1 < 2 ^ 64)

/-- The high-TC guard (bb2, bb4–bb5). -/
def stores (c : Call) : Bool := CompiledLearnProgram.newerTc c.highTc c.tc.view

/-- The argument of `advance_to(_, true)`, if the call reaches it: the checked sum of bb0–bb1,
then the guard (bb13–bb14). -/
def next (c : Call) : Option View :=
  CompiledViewInvariantProgram.tcNext c.tc.view.toFin c.view.toFin c.awaiting

/-- The forward test (bb15–bb21). -/
def forwards (c : Call) : Bool := c.otherLeader && !c.justify && c.leaderKey

/-- **The call's effects, in order.** None when `tc.view + 1` overflows. -/
def effects (c : Call) : List Effect :=
  if finite c then
    (if stores c then [.storeTc] else []) ++
    (match c.tc.highPqc with
     | some qc => [.onQc qc]
     | none => []) ++
    (match next c with
     | some w => (if forwards c then [.send] else []) ++ [.advance w]
     | none => [])
  else []

/-- `Core.high_tc` (as its view) after the call. -/
def highTcAfter (c : Call) : Option UInt64 := if finite c && stores c then some c.tc.view else c.highTc

/-- Every call site of `on_verified_tc` with its constant `justify` argument. -/
def callers : List (String × Bool) := [{callers_lean}]

/-- The `Core` calls of the forward branch. -/
def forwardWindow : List String := [{window}]

end Sumeragi.CompiledVerifiedTcProgram
"""


def generate(mir):
    return render(extracted(mir))


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled on_verified_tc matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
