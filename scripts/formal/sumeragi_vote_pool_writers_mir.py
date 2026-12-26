#!/usr/bin/env python3
"""Inventory the writers of the reducer's vote pool (`Core.votes`) from the pinned rustc MIR.

`CompiledRules.FormedQc` derives pool custody at a formation call from a chain of
`FormationReentry.Step`s that starts at the fresh pool of `enter_height`. Two of the step kinds
are honest only if no unlisted function writes the pool: `Step.keep` ("this write adds no
share") and `Step.later` (a write that ends above the formation height). This translator reads
the unoptimized dev-profile MIR of the `iroha_sumeragi` library and fails with `Unsupported`
unless all of the following hold:

* Field places. Every statement that names a `Pools`-typed field place is a shared borrow
  (`_n = &(...)`), a mutable borrow (`_n = &mut (...)`), an assignment to the place, or a
  `drop` of it; the field is `Core.votes` (index read from the `Core` aggregate). Raw borrows,
  moves and copies fail. The mutating accesses, by function and kind, are exactly `MUTATIONS`:
  `enter_height` drops the old value and assigns the new one (on the normal edge and in the
  drop's cleanup block, the same local), `advance_to` and `pool_insert` borrow it mutably.
* Mutating methods. The functions with a `&mut Pools` parameter are exactly `insert` and
  `retain_views`; every reference to them, to `Pools::new` and to `Core::pool_insert` is a direct
  call, from the reviewed callers (`POOL_CALLS`, `POOL_INSERT_CALLERS`). No `Clone` or
  `Default` of `Pools` is referenced, and `Pools` values are built only by its own `new`,
  `clone` and `default`.
* Values written. `enter_height` assigns the result of a `Pools::new` call of its own body, and
  `blank` (the only function that builds a `Core`) builds `votes` from a `Pools::new` call.
* Removal only. `retain_views` and its closure match the reviewed templates (`EXPECTED`): one
  `BTreeMap::retain` call whose predicate reads the key's view and never touches the value.
* No whole-`Core` write (`sumeragi_cache_writers_mir.whole_core`): no `*self = ...`,
  `mem::replace`/`swap`/`take`, `ptr::write` or `clone_from` of a `Core`, and only `blank`
  builds one.

Trusted: `BTreeMap::retain` removes exactly the entries whose predicate is false and changes no
other entry; `Pools::insert` is `VotePool.put` (`sumeragi_pool_mir`). Which height a write
leaves the site at, and which share a `pool_insert` call adds, are the `Step` premises
themselves, not checked here.

The inventory is emitted into `formal/lean/Sumeragi/CompiledVotePoolWritersProgram.lean`.
Usage: `--check` (compare with the generated file, exit 1 on any difference or unsupported
MIR), `--write` (regenerate), `--mir FILE` (use a retained reducer MIR instead of compiling).
Prerequisites: Python 3.11+, and for a fresh compile the pinned Rust toolchain.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cache_writers_mir as cache_writers  # noqa: E402
import sumeragi_cert_cache_mir as common  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledVotePoolWritersProgram.lean"
VOTES = "crates/iroha_sumeragi/src/machine/votes.rs"

# Every access that can change `Core.votes`, as (function, kind), in MIR order. `enter_height`
# drops the old pool and assigns the new one on the normal edge and in the drop's cleanup block.
MUTATIONS = [
    ("round.rs::enter_height", "drop"),
    ("round.rs::enter_height", "assign"),
    ("round.rs::enter_height", "assign"),
    ("timeout.rs::advance_to", "borrowMut"),
    ("votes.rs::pool_insert", "borrowMut"),
]

# The `&mut Pools` methods, `Pools::new`, and their only callers, as (caller, method), in MIR order.
POOL_METHODS = ["insert", "retain_views", "new"]
POOL_MUTATORS = ["insert", "retain_views"]
POOL_CALLS = [
    ("restart.rs::blank", "new"),
    ("round.rs::enter_height", "new"),
    ("timeout.rs::advance_to", "retain_views"),
    ("votes.rs::pool_insert", "insert"),
]

# The callers of `Core::pool_insert`, in MIR order, with the `FormationReentry.Step` each is.
POOL_INSERT_CALLERS = [
    ("restart.rs::restore_round", "own", "the Prepare `record_vote` re-issues for a record with a signed reservation"),
    ("votes.rs::on_vote", "remote", "a share `on_vote` verified"),
    ("votes.rs::cast_vote", "own", "the vote `record_vote` just returned"),
]

# The functions that build a `Pools` value: its own constructor and derived impls.
POOL_BUILDERS = ["votes.rs::clone", "votes.rs::default", "votes.rs::new"]

# Reviewed normalized bodies of the removal (`common.program`).
EXPECTED = {
    "retain_views": """()
bb0: _5 = &mut ((*_1).1: std::collections::BTreeMap<(u64, message::VoteKind), @Vec<@Option<message::Vote>>>); _7 = &_2; _8 = &_3; _6 = {closure retain_views::{closure#0}} { lo: move _7, hi: move _8 }; _4 = BTreeMap::<(u64, VoteKind), @Vec<@Option<Vote>>>::retain::<{closure retain_views::{closure#0}}>(move _5, move _6) => bb1;
bb1: return;""",
    "retain_views::{closure#0}": """bool
bb0: _4 = &((*_2).0: u64); _9 = no_retag copy ((*_1).0: &u64); _7 = copy (*_9); _10 = no_retag copy ((*_1).1: &u64); _8 = copy (*_10); _6 = std::ops::RangeInclusive::<u64>::new(move _7, move _8) => bb1;
bb1: _5 = &_6; _0 = std::ops::RangeInclusive::<u64>::contains::<u64>(move _5, copy _4) => bb2;
bb2: return;""",
}

PLACE = re.compile(r"\.(\d+): (?:machine::votes::)?Pools\)")
NORMAL = cache_writers.NORMAL


def insist(ok, message):
    if not ok:
        raise Unsupported("vote pool writers MIR: " + str(message))


def access_kind(row):
    """How one statement uses the `Pools` field place it names."""
    if re.fullmatch(r"_\d+ = &mut \(.+;", row):
        return "borrowMut"
    if re.fullmatch(r"_\d+ = &\(.+;", row):
        return "borrow"
    if re.fullmatch(r"\(\(\*_\d+\)\.\d+: (?:machine::votes::)?Pools\) = .+;", row):
        return "assign"
    if re.fullmatch(r"drop\(\(\(\*_\d+\)\.\d+: (?:machine::votes::)?Pools\)\) -> .+;", row):
        return "drop"
    raise Unsupported(f"vote pool writers MIR: unsupported use of the vote pool: {row}")


def places(mir):
    """(function, kind, row) for every statement naming a `Pools` field place, in MIR order."""
    votes = reader.fields(mir, "Core").get("votes")
    insist(votes is not None, "Core has no field votes")
    out = []
    for full, _, _, body in common.functions(mir):
        for line in body.splitlines():
            row = line.strip()
            if row.startswith("debug ") or row.startswith("let ") or not PLACE.search(row):
                continue
            insist(all(int(i) == votes for i in PLACE.findall(row)), f"Pools field other than Core.votes: {row}")
            out.append((cache_writers.short_name(full), access_kind(row), row))
    return out


def pool_reference(name):
    """Every spelling rustc uses for the inherent `Pools` function `name`, not its nested items."""
    return re.compile(r"(?<![\w:])(?:(?:machine::)?votes::)?Pools::" + re.escape(name) + r"(?![\w])(?!::(?!<))")


def direct_calls(mir, pattern, what):
    """(caller, offset) for every reference matching `pattern`; each must be a direct call statement."""
    items = cache_writers.headers(mir)
    found = []
    for hit in pattern.finditer(mir):
        start = mir.rfind("\n", 0, hit.start()) + 1
        end = mir.find("\n", hit.end())
        line = mir[start:end]
        callee = mir[hit.start():hit.end()]
        insist(re.fullmatch(r"        _\d+ = " + re.escape(callee) + r"\(.*\)" + NORMAL, line),
               f"non-call reference to {what}: {line.strip()}")
        found.append((start, cache_writers.short_name(cache_writers.enclosing(mir, items, start))))
    return found


def pool_calls(mir):
    found = []
    for name in POOL_METHODS:
        found.extend((start, caller, name) for start, caller in direct_calls(mir, pool_reference(name), "Pools::" + name))
    return [(caller, name) for _, caller, name in sorted(found)]


def pool_insert_callers(mir):
    return [caller for _, caller in sorted(direct_calls(mir, cache_writers.reference("pool_insert"), "pool_insert"))]


def mutators(mir):
    """Short names of the functions with a `&mut Pools` parameter."""
    out = []
    for full, params, _, _ in common.functions(mir):
        if re.search(r"(?:^|, )_\d+: &mut (?:machine::votes::)?Pools(?:,|$)", params):
            out.append(re.sub(r"^[\w:]*<impl at [^>]+>::", "", full))
    return sorted(out)


def builders(mir):
    out = []
    for full, _, _, body in common.functions(mir):
        if re.search(r"= (?:machine::votes::)?Pools \{", body):
            out.append(cache_writers.short_name(full))
    return sorted(set(out))


def body_of(mir, short):
    hits = [body for full, _, _, body in common.functions(mir) if cache_writers.short_name(full) == short]
    insist(len(hits) == 1, f"expected one function {short}, found {len(hits)}")
    return hits[0]


def defined_by_new(body, local):
    return re.search(r"^        " + re.escape(local) + r" = (?:(?:machine::)?votes::)?Pools::new\(", body, re.M)


def fresh_values(mir):
    """`enter_height` assigns, and `blank` builds `Core.votes` from, a `Pools::new` of their own body."""
    body = body_of(mir, "round.rs::enter_height")
    assigned = re.findall(r"^        \(\(\*_1\)\.\d+: (?:machine::votes::)?Pools\) = move (_\d+);$", body, re.M)
    insist(len(set(assigned)) == 1 and defined_by_new(body, assigned[0]), f"enter_height assigns {assigned}")
    body = body_of(mir, "restart.rs::blank")
    built = re.findall(r"^        _\d+ = (?:machine::)?Core \{ .*?\bvotes: move (_\d+)\b.* \};$", body, re.M)
    insist(len(built) == 1 and defined_by_new(body, built[0]), f"blank builds votes from {built}")


def check(mir):
    found = places(mir)
    mutations = [(caller, kind) for caller, kind, _ in found if kind != "borrow"]
    insist(mutations == MUTATIONS, "vote pool mutations differ from the reviewed list:\n"
           + "\n".join(f"  {c}: {k}" for c, k in mutations))
    insist(mutators(mir) == sorted(POOL_MUTATORS), f"functions with a &mut Pools parameter: {mutators(mir)}")
    calls = pool_calls(mir)
    insist(calls == POOL_CALLS, "Pools calls differ from the reviewed list:\n"
           + "\n".join(f"  {c} -> {m}" for c, m in calls))
    callers = pool_insert_callers(mir)
    insist(callers == [c for c, _, _ in POOL_INSERT_CALLERS], f"pool_insert callers: {callers}")
    insist(not re.search(r"<(?:(?:machine::)?votes::)?Pools as [\w:]*(?:Clone|Default)>::", mir),
           "a Clone or Default of Pools is referenced")
    insist(builders(mir) == POOL_BUILDERS, f"functions building a Pools value: {builders(mir)}")
    fresh_values(mir)
    for name, text in EXPECTED.items():
        actual = common.program(mir, VOTES, name)
        insist(actual == text, f"Pools::{name} differs from its template:\n{actual}")
    writes, core_builders = cache_writers.whole_core(mir)
    insist(writes == [], "whole-Core writes:\n" + "\n".join(writes))
    insist(core_builders == ["restart.rs::blank"], f"functions building a Core: {core_builders}")
    readers = []
    for caller, kind, _ in found:
        if kind == "borrow" and caller not in readers:
            readers.append(caller)
    return mutations, calls, callers, readers


def quote(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def render(result):
    mutations, calls, callers, readers = result
    mutation_rows = ",\n".join(f"  ({quote(c)}, .{k})" for c, k in mutations)
    call_rows = ",\n".join(f"  ({quote(c)}, {quote(m)})" for c, m in calls)
    step = {c: (s, doc) for c, s, doc in POOL_INSERT_CALLERS}
    insert_rows = ",\n".join(f"  /- {step[c][1]} -/\n  ({quote(c)}, .{step[c][0]})" for c in callers)
    reader_rows = ", ".join(quote(r) for r in readers)
    return f"""-- Generated by scripts/formal/sumeragi_vote_pool_writers_mir.py from the pinned reducer MIR. Do not edit.

/-! # Writers of the vote pool

Every statement of the reducer that can change `Core.votes`, the `&mut Pools` methods and their
callers, and the callers of `Core::pool_insert`, read from the MIR and checked against the
reviewed lists. The translator also checks that `enter_height` and `blank` write a fresh
`Pools::new`, that `retain_views` only removes view rows, and that no statement writes a whole
`Core`. `CompiledRules.FormedQc` reads these as the writers behind its `FormationReentry.Step`s:
`enter_height`/`blank` are the fresh pool (the chain's start, or `Step.later`), `advance_to`'s
`retain_views` is `Step.keep`, and each `pool_insert` caller is `Step.own` or `Step.remote`;
every other reducer write leaves the pool unchanged. -/
namespace Sumeragi.CompiledVotePoolWritersProgram

/-- How a statement changes `Core.votes`. -/
inductive Access where
  /-- `Core.votes = Pools::new(n)` (`enter_height`). -/
  | assign
  /-- The drop of the replaced pool. -/
  | drop
  /-- A mutable borrow passed to a `&mut Pools` method. -/
  | borrowMut
  deriving DecidableEq, Repr

/-- Every statement that can change `Core.votes`, as (function, access), in MIR order. -/
def mutations : List (String × Access) := [
{mutation_rows}
]

/-- Every call of a `&mut Pools` method (`insert`, `retain_views`) or of `Pools::new`, as
(caller, method), in MIR order. -/
def poolCalls : List (String × String) := [
{call_rows}
]

/-- The `FormationReentry.Step` kind of a `pool_insert` call. -/
inductive Insert where
  | own
  | remote
  deriving DecidableEq, Repr

/-- Every caller of `Core::pool_insert`, in MIR order, with the step it is. -/
def poolInsertCallers : List (String × Insert) := [
{insert_rows}
]

/-- The functions that borrow `Core.votes` immutably (reads; `pool_insert` also writes). -/
def readers : List String := [{reader_rows}]

end Sumeragi.CompiledVotePoolWritersProgram
"""


def generate(mir):
    return render(check(mir))


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled vote pool writers match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
