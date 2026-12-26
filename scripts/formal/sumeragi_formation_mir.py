"""Translate Core::retry_certificates and its closures to Lean.

The candidate loop of `retry_certificates` (crates/iroha_sumeragi/src/machine/
votes.rs) retries `try_form_qc` from the retained vote pools. Every block of
the method, of its three closures, of `same_height`, `local_fault` and
`Vote::value` is a reviewed row below and is matched exactly, except for named
slots that are read from the compiler output and carried into the generated
Lean: the closure types, the count comparison, the count constants of the
value map, the destinations of the same-height switch after `try_form_qc` and
the height comparison of `same_height`. `try_form_qc` itself is matched
against the reviewed rows of `sumeragi_pool_mir`, so its refusal paths are
the reviewed ones: a refusal returns, or reports `local_fault`, which writes
only the Core's action vector (field 13).

Unknown blocks, statements, calls or slot values raise `Unsupported`.
"""
from __future__ import annotations

import argparse
import re
from pathlib import Path

import sumeragi_pool_mir as pool
import sumeragi_reducer_mir as mir_reader
from sumeragi_reducer_mir import Unsupported

OUTPUT = mir_reader.ROOT / "formal/lean/Sumeragi/CompiledFormationProgram.lean"

VOTES = "crates/iroha_sumeragi/src/machine/votes.rs"
MACHINE = "crates/iroha_sumeragi/src/machine/mod.rs"
MESSAGE = "crates/iroha_sumeragi/src/message.rs"
CLOSURE = r"\{closure@crates/iroha_sumeragi/src/machine/votes\.rs:\d+:\d+: \d+:\d+\}"


def insist(value, message):
    if not value:
        raise Unsupported("formation MIR: " + str(message))


ITEMS = {
    "retry_certificates": (VOTES, "retry_certificates", r"\(_1: &mut Core\) -> \(\)"),
    "retry_certificates::{closure#0}": (
        VOTES, "retry_certificates::{closure#0}",
        rf"\(_1: &mut {CLOSURE}, _2: &std::vec::Vec<std::option::Option<Vote>>\) -> std::option::Option<Vote>"),
    "retry_certificates::{closure#0}::{closure#0}": (
        VOTES, "retry_certificates::{closure#0}::{closure#0}", rf"\(_1: {CLOSURE}\) -> \(usize, Vote\)"),
    "retry_certificates::{closure#0}::{closure#1}": (
        VOTES, "retry_certificates::{closure#0}::{closure#1}",
        rf"\(_1: &mut {CLOSURE}, _2: \(usize, Vote\)\) -> std::option::Option<Vote>"),
    "retry_certificates::{closure#1}": (
        VOTES, "retry_certificates::{closure#1}", rf"\(_1: &mut {CLOSURE}, _2: &TimeoutVote\) -> u64"),
    "same_height": (MACHINE, "same_height", r"\(_1: &Core, _2: u64\) -> bool"),
    "local_fault": (MACHINE, "local_fault", r"\(_1: &mut Core, _2: LocalFault\) -> \(\)"),
    "value": (MESSAGE, "value", r"\(_1: &Vote\) -> \(Hash32, Hash32\)"),
}

# Named slots read from the compiler output. A name that occurs twice in one
# row must have the same value at both places.
CAPTURE = {"rel": r"Le|Ge|Lt|Gt|Eq|Ne", "zero": r"bb\d+", "other": r"bb\d+",
           "init": r"\d+", "step": r"\d+"}


def item(mir, key):
    path, name, signature = ITEMS[key]
    owner = r"[\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>"
    hits = pool.header_matches(mir, rf"^fn {owner}::{re.escape(name)}{signature} \{{$")
    insist(len(hits) == 1, key + " owner, name or signature")
    end = mir.find("\n}", hits[0].end())
    insist(end >= 0, key + " body")
    return mir[hits[0].start():end + 2]


def closure_type(body):
    found = re.match(rf"^fn [^\n]*?\(_1: (?:&mut )?({CLOSURE})(?:, |\))", body)
    insist(found, "closure receiver type")
    return found[1]


def match_row(template, actual, literals, where):
    pattern, seen = "", set()
    for piece in re.split(r"(«\w+»)", template):
        slot = re.fullmatch(r"«(\w+)»", piece)
        if not slot:
            pattern += re.escape(piece)
        elif slot[1] in literals:
            pattern += re.escape(literals[slot[1]])
        elif slot[1] in seen:
            pattern += f"(?P={slot[1]})"
        else:
            insist(slot[1] in CAPTURE, f"unknown slot {slot[1]}")
            seen.add(slot[1])
            pattern += f"(?P<{slot[1]}>{CAPTURE[slot[1]]})"
    hit = re.fullmatch(pattern, actual)
    insist(hit, f"{where}: {actual}")
    return hit.groupdict()


def decode(mir, key, literals):
    """Match every normal and cleanup block of one item; return the slot values."""
    graph = pool.caller_blocks(item(mir, key))
    rows = ROWS[key]
    insist(set(graph) == set(rows), key + " missing or extra block")
    slots = {}
    for n, (cleanup, body) in graph.items():
        want_cleanup, template = rows[n]
        insist(cleanup == want_cleanup, f"{key} bb{n} cleanup flag")
        slots[n] = match_row(template, "\n".join(body), literals, f"{key} bb{n}")
    return slots


def rel(op):
    insist(op in pool.REL, f"comparison {op}")
    return pool.REL[op]


def program(mir):
    # The pool translator's reviewed rows of try_form_qc fix its refusal paths.
    pool.decode_caller(mir, "try_form_qc")
    mir_reader.check_vote_clone(mir)
    layout = pool.fields(mir, "Vote")
    insist(layout.get("block_hash") == 5 and layout.get("result") == 6, "Vote field layout")
    literals = {
        "closure0": closure_type(item(mir, "retry_certificates::{closure#0}")),
        "initVote": closure_type(item(mir, "retry_certificates::{closure#0}::{closure#0}")),
        "closure00": closure_type(item(mir, "retry_certificates::{closure#0}::{closure#1}")),
        "closure1": closure_type(item(mir, "retry_certificates::{closure#1}")),
    }
    insist(len(set(literals.values())) == 4, "distinct closure types")
    loop = decode(mir, "retry_certificates", literals)
    row = decode(mir, "retry_certificates::{closure#0}", literals)
    initial = decode(mir, "retry_certificates::{closure#0}::{closure#0}", literals)
    pick = decode(mir, "retry_certificates::{closure#0}::{closure#1}", literals)
    decode(mir, "retry_certificates::{closure#1}", literals)
    height = decode(mir, "same_height", literals)
    decode(mir, "local_fault", literals)
    decode(mir, "value", literals)

    exits = {loop[12]["zero"], loop[12]["other"]}
    insist(exits == {"bb13", "bb14"}, "same_height switch destinations")
    stay_continues = loop[12]["other"] == "bb13"
    if stay_continues:
        tail = ("(if stay (attempt s v) then retryCalls attempt stay (attempt s v) rest else [])",
                "if stay (attempt s v) then retryLoop attempt stay (attempt s v) rest else (attempt s v, false)")
    else:
        tail = ("(if stay (attempt s v) then [] else retryCalls attempt stay (attempt s v) rest)",
                "if stay (attempt s v) then (attempt s v, false) else retryLoop attempt stay (attempt s v) rest")
    init, step = int(initial[1]["init"]), int(row[13]["step"])
    count = rel(pick[0]["rel"])
    same = rel(height[0]["rel"])
    return f'''-- Generated by scripts/formal/sumeragi_formation_mir.py
import Sumeragi.CompiledPoolProgram

/-! Normal-return projection of `Core::retry_certificates`
(crates/iroha_sumeragi/src/machine/votes.rs) and `Core::same_height`
(crates/iroha_sumeragi/src/machine/mod.rs).

Each call of the candidate loop is `try_form_qc` (`CompiledPoolProgram.tryForm`
with its consumer). A refused `try_form_qc` returns or calls `local_fault`,
which writes only the Core's action vector (field 13): pool and site are
unchanged. The TC loop that follows the candidate loop is a frame here. -/
namespace Sumeragi.CompiledFormationProgram
open VotePool

/-- retry_certificates::{{closure#0}}::{{closure#0}}: `(count >= q).then_some(vote)`. -/
def retryPick (q : Nat) (entry : Nat × Vote) : Option Vote :=
  if (decide (entry.1 {count} q)) then some entry.2 else none

/-- One `values.entry(vote.value()).or_insert(({init}, *vote)).0 += {step}` on the
value-keyed map, entries in insertion order. The usize overflow assertion is
not a normal return. -/
def retryEntry (v : Vote) : List (Value × Nat × Vote) → List (Value × Nat × Vote)
  | [] => [(v.fields.value, {init} + {step}, v)]
  | e :: rest => if e.1 = v.fields.value then (e.1, e.2.1 + {step}, e.2.2) :: rest else e :: retryEntry v rest

/-- retry_certificates::{{closure#0}} on one slot vector. `order` lists the map's
entries in its key order (`BTreeMap::into_values`). -/
def retryRow (order : List (Value × Nat × Vote) → List (Value × Nat × Vote)) (q : Nat)
    (row : List (Option Vote)) : Option Vote :=
  ((order ((row.filterMap id).foldl (fun m v => retryEntry v m) [])).map
    (fun e => (e.2.1, e.2.2))).findSome? (retryPick q)

/-- The collected candidates: the slot vectors in the pool map's key order. -/
def retryCandidates (order : List (Value × Nat × Vote) → List (Value × Nat × Vote)) (q : Nat)
    (rows : List (List (Option Vote))) : List Vote :=
  rows.filterMap (retryRow order q)

/-- The try_form_qc calls of the candidate loop, each with the state it runs on. -/
def retryCalls {{σ : Type}} (attempt : σ → Vote → σ) (stay : σ → Bool) : σ → List Vote → List (σ × Vote)
  | _, [] => []
  | s, v :: rest => (s, v) :: {tail[0]}

/-- The state after the candidate loop and whether the TC loop runs. -/
def retryLoop {{σ : Type}} (attempt : σ → Vote → σ) (stay : σ → Bool) : σ → List Vote → σ × Bool
  | s, [] => (s, true)
  | s, v :: rest => {tail[1]}

/-- same_height: `height == h0 && !awaiting && halted.is_none()`. -/
def sameHeight (s : Site) (h0 : UInt64) : Bool :=
  if (decide (s.height {same} h0)) then (if s.awaiting then false else !s.halted) else false

/-- The candidate loop of retry_certificates from a state with site `site s`:
the height read at entry (field 20) is the same-height reference. -/
def retryCertificates {{σ : Type}} (site : σ → Site) (attempt : σ → Vote → σ)
    (order : List (Value × Nat × Vote) → List (Value × Nat × Vote)) (q : Nat)
    (rows : List (List (Option Vote))) (s : σ) : List (σ × Vote) :=
  retryCalls attempt (fun t => sameHeight (site t) (site s).height) s (retryCandidates order q rows)

end Sumeragi.CompiledFormationProgram
'''


generate = program


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path, help="use retained reducer library MIR")
    args = parser.parse_args(argv)
    try:
        source = args.mir.read_text(encoding="utf-8") if args.mir else mir_reader.compile_mir()
        expected = program(source)
        previous = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else None
        if args.write:
            if expected != previous:
                OUTPUT.write_text(expected, encoding="utf-8")
        elif expected != previous:
            raise Unsupported("generated CompiledFormationProgram.lean differs")
    except Unsupported as error:
        print(error)
        return 1
    print("compiled retry formation program matches reducer MIR")
    return 0


# Reviewed MIR rows. «name» marks a slot: closure types are literals taken from
# the closure items' receivers, the others are read and interpreted above.
ROWS = {
    "retry_certificates": {
        0: (False, """_2 = copy ((*_1).20: u64);
_4 = &(((*_1).22: types::HeightConfig).1: types::Committee);
_3 = Committee::q(move _4) -> [return: bb1, unwind continue];"""),
        1: (False, """_8 = &(((*_1).54: machine::votes::Pools).1: std::collections::BTreeMap<(u64, message::VoteKind), std::vec::Vec<std::option::Option<message::Vote>>>);
_7 = BTreeMap::<(u64, VoteKind), std::vec::Vec<std::option::Option<Vote>>>::values(move _8) -> [return: bb2, unwind continue];"""),
        2: (False, """_10 = &_3;
_9 = «closure0» { q: move _10 };
_6 = <std::collections::btree_map::Values<'_, (u64, VoteKind), std::vec::Vec<std::option::Option<Vote>>> as Iterator>::filter_map::<Vote, «closure0»>(move _7, move _9) -> [return: bb3, unwind continue];"""),
        3: (False, """_5 = <FilterMap<std::collections::btree_map::Values<'_, (u64, VoteKind), std::vec::Vec<std::option::Option<Vote>>>, «closure0»> as Iterator>::collect::<std::vec::Vec<Vote>>(move _6) -> [return: bb4, unwind continue];"""),
        4: (False, """_11 = <std::vec::Vec<Vote> as IntoIterator>::into_iter(copy _5) -> [return: bb5, unwind continue];"""),
        5: (False, """_12 = move _11;
goto -> bb6;"""),
        6: (False, """_14 = &mut _12;
_13 = <std::vec::IntoIter<Vote> as Iterator>::next(copy _14) -> [return: bb7, unwind: bb33];"""),
        7: (False, """_15 = discriminant(_13);
switchInt(move _15) -> [0: bb10, 1: bb9, otherwise: bb8];"""),
        8: (False, """unreachable;"""),
        9: (False, """_16 = move ((_13 as Some).0: message::Vote);
_18 = &_16;
_17 = votes::<impl Core>::try_form_qc(copy _1, copy _18) -> [return: bb11, unwind: bb32];"""),
        10: (False, """drop(_12) -> [return: bb15, unwind continue];"""),
        11: (False, """_20 = &(*_1);
_19 = Core::same_height(move _20, copy _2) -> [return: bb12, unwind: bb32];"""),
        12: (False, """switchInt(move _19) -> [0: «zero», otherwise: «other»];"""),
        13: (False, """drop(_16) -> [return: bb6, unwind: bb33];"""),
        14: (False, """drop(_16) -> [return: bb29, unwind: bb33];"""),
        15: (False, """_26 = &((*_1).55: std::vec::Vec<std::option::Option<message::TimeoutVote>>);
_25 = <std::vec::Vec<std::option::Option<TimeoutVote>> as Deref>::deref(move _26) -> [return: bb16, unwind continue];"""),
        16: (False, """_24 = core::slice::<impl [std::option::Option<TimeoutVote>]>::iter(copy _25) -> [return: bb17, unwind continue];"""),
        17: (False, """_23 = <std::slice::Iter<'_, std::option::Option<TimeoutVote>> as Iterator>::flatten(move _24) -> [return: bb18, unwind continue];"""),
        18: (False, """_22 = <std::iter::Flatten<std::slice::Iter<'_, std::option::Option<TimeoutVote>>> as Iterator>::map::<u64, «closure1»>(move _23, const ZeroSized: «closure1») -> [return: bb19, unwind continue];"""),
        19: (False, """_21 = <std::iter::Map<std::iter::Flatten<std::slice::Iter<'_, std::option::Option<TimeoutVote>>>, «closure1»> as Iterator>::collect::<BTreeSet<u64>>(move _22) -> [return: bb20, unwind continue];"""),
        20: (False, """_27 = <BTreeSet<u64> as IntoIterator>::into_iter(copy _21) -> [return: bb21, unwind continue];"""),
        21: (False, """_28 = move _27;
goto -> bb22;"""),
        22: (False, """_30 = &mut _28;
_29 = <std::collections::btree_set::IntoIter<u64> as Iterator>::next(copy _30) -> [return: bb23, unwind: bb31];"""),
        23: (False, """_31 = discriminant(_29);
switchInt(move _31) -> [0: bb25, 1: bb24, otherwise: bb8];"""),
        24: (False, """_32 = copy ((_29 as Some).0: u64);
_33 = timeout::<impl Core>::try_form_tc(copy _1, copy _32) -> [return: bb26, unwind: bb31];"""),
        25: (False, """drop(_28) -> [return: bb30, unwind continue];"""),
        26: (False, """_35 = &(*_1);
_34 = Core::same_height(move _35, copy _2) -> [return: bb27, unwind: bb31];"""),
        27: (False, """switchInt(move _34) -> [0: bb28, otherwise: bb22];"""),
        28: (False, """drop(_28) -> [return: bb30, unwind continue];"""),
        29: (False, """drop(_12) -> [return: bb30, unwind continue];"""),
        30: (False, """return;"""),
        31: (True, """drop(_28) -> [return: bb34, unwind terminate(cleanup)];"""),
        32: (True, """drop(_16) -> [return: bb33, unwind terminate(cleanup)];"""),
        33: (True, """drop(_12) -> [return: bb34, unwind terminate(cleanup)];"""),
        34: (True, """resume;"""),
    },
    "retry_certificates::{closure#0}": {
        0: (False, """_24 = const false;
_24 = const true;
_3 = BTreeMap::<(Hash32, Hash32), (usize, Vote)>::new() -> [return: bb1, unwind continue];"""),
        1: (False, """_7 = <std::vec::Vec<std::option::Option<Vote>> as Deref>::deref(copy _2) -> [return: bb2, unwind: bb21];"""),
        2: (False, """_6 = core::slice::<impl [std::option::Option<Vote>]>::iter(copy _7) -> [return: bb3, unwind: bb21];"""),
        3: (False, """_5 = <std::slice::Iter<'_, std::option::Option<Vote>> as Iterator>::flatten(move _6) -> [return: bb4, unwind: bb21];"""),
        4: (False, """_4 = <std::iter::Flatten<std::slice::Iter<'_, std::option::Option<Vote>>> as IntoIterator>::into_iter(move _5) -> [return: bb5, unwind: bb21];"""),
        5: (False, """_8 = move _4;
goto -> bb6;"""),
        6: (False, """_10 = &mut _8;
_9 = <std::iter::Flatten<std::slice::Iter<'_, std::option::Option<Vote>>> as Iterator>::next(copy _10) -> [return: bb7, unwind: bb21];"""),
        7: (False, """_11 = discriminant(_9);
switchInt(move _11) -> [0: bb10, 1: bb9, otherwise: bb8];"""),
        8: (False, """unreachable;"""),
        9: (False, """_12 = copy ((_9 as Some).0: &message::Vote);
_15 = &mut _3;
_16 = Vote::value(copy _12) -> [return: bb11, unwind: bb21];"""),
        10: (False, """_24 = const false;
_21 = move _3;
_20 = BTreeMap::<(Hash32, Hash32), (usize, Vote)>::into_values(move _21) -> [return: bb15, unwind: bb21];"""),
        11: (False, """_14 = BTreeMap::<(Hash32, Hash32), (usize, Vote)>::entry(move _15, move _16) -> [return: bb12, unwind: bb21];"""),
        12: (False, """_17 = «initVote» { vote: copy _12 };
_13 = std::collections::btree_map::Entry::<'_, (Hash32, Hash32), (usize, Vote)>::or_insert_with::<«initVote»>(move _14, move _17) -> [return: bb13, unwind: bb21];"""),
        13: (False, """_18 = AddWithOverflow(copy ((*_13).0: usize), const «step»_usize);
assert(!move (_18.1: bool), "attempt to compute `{} + {}`, which would overflow", copy ((*_13).0: usize), const «step»_usize) -> [success: bb14, unwind: bb21];"""),
        14: (False, """((*_13).0: usize) = move (_18.0: usize);
goto -> bb6;"""),
        15: (False, """_19 = &mut _20;
_23 = no_retag copy ((*_1).0: &usize);
_22 = «closure00» { q: copy _23 };
_0 = <std::collections::btree_map::IntoValues<(Hash32, Hash32), (usize, Vote)> as Iterator>::find_map::<Vote, «closure00»>(move _19, move _22) -> [return: bb16, unwind: bb18];"""),
        16: (False, """drop(_20) -> [return: bb17, unwind: bb21];"""),
        17: (False, """_24 = const false;
return;"""),
        18: (True, """drop(_20) -> [return: bb21, unwind terminate(cleanup)];"""),
        19: (True, """resume;"""),
        20: (True, """drop(_3) -> [return: bb19, unwind terminate(cleanup)];"""),
        21: (True, """switchInt(copy _24) -> [0: bb19, otherwise: bb20];"""),
    },
    "retry_certificates::{closure#0}::{closure#0}": {
        0: (False, """_3 = no_retag copy (_1.0: &message::Vote);
_2 = <Vote as Clone>::clone(copy _3) -> [return: bb1, unwind continue];"""),
        1: (False, """_0 = (const «init»_usize, move _2);
return;"""),
    },
    "retry_certificates::{closure#0}::{closure#1}": {
        0: (False, """_3 = copy (_2.0: usize);
_4 = move (_2.1: message::Vote);
_7 = no_retag copy ((*_1).0: &usize);
_6 = copy (*_7);
_5 = «rel»(copy _3, move _6);
_0 = core::bool::<impl bool>::then_some::<Vote>(move _5, copy _4) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    "retry_certificates::{closure#1}": {
        0: (False, """_0 = copy ((*_2).3: u64);
return;"""),
    },
    "same_height": {
        0: (False, """_4 = copy ((*_1).20: u64);
_3 = «rel»(move _4, copy _2);
switchInt(move _3) -> [0: bb3, otherwise: bb1];"""),
        1: (False, """_5 = copy ((*_1).19: bool);
switchInt(move _5) -> [0: bb2, otherwise: bb3];"""),
        2: (False, """_6 = &((*_1).11: std::option::Option<api::HaltReason>);
_0 = std::option::Option::<HaltReason>::is_none(move _6) -> [return: bb4, unwind continue];"""),
        3: (False, """_0 = const false;
goto -> bb4;"""),
        4: (False, """return;"""),
    },
    "local_fault": {
        0: (False, """_4 = &mut ((*_1).13: std::vec::Vec<api::Action>);
_5 = Action::LocalFault(copy _2);
_3 = std::vec::Vec::<Action>::push(move _4, move _5) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    "value": {
        0: (False, """_2 = copy ((*_1).5: types::Hash32);
_3 = copy ((*_1).6: types::Hash32);
_0 = (move _2, move _3);
return;"""),
    },
}


if __name__ == "__main__":
    raise SystemExit(main())
