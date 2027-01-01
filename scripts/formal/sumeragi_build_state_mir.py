#!/usr/bin/env python3
"""Compile the leader's build state machine and the block store from the pinned rustc MIR.

A fresh block above view zero is justified by the `Core.high_tc` that
`request_authoring` reads. Positive-view builds start on a TC without a high
or after a fetch retry with a checked exclusion. The alternate is observed
again before proposing. The other own-proposal paths need bodies stored
under their hash (`keyed`). This translator
reads, from the unoptimized dev-profile MIR of `iroha_sumeragi`:

* the complete normal blocks of `aim_proposal`, `retry_excluded_high` and its closures,
  `request_build`, `build_tick`, `wait_for_work`,
  `on_payload_built`, `on_control_witness_built`, `on_payload_ready`,
  `reset_view`, `put_body`, `wanted_body_hash`, `on_body` and the retain
  closure of `prune_bodies`, and the reviewed windows of `enter_height` (the
  view, build and `high_tc` resets and the final `propose`/`restore_round`),
  `restore_round` (up to its view write), `commit_height` (its build reset),
  `prune_bodies` and `flush_pending_apply` (their store edits), against reviewed
  templates; the comparisons and constants that decide the build transitions
  are read from the MIR and emitted into `CompiledBuildStateProgram.lean`;
* the writer inventory of `Core.view` (each writer writes it once), `Core.build`,
  `Core.fresh_build`, `Core.high_tc`, `Core.blocks` and `Core.crypto`: every
  statement that assigns, drops or mutably borrows them, the one `Core`
  aggregate (`Core::blank`) with the values it stores, and no whole-`Core`
  store; every writer is a modeled function;
* the modeled call graph: for each modeled function, the modeled functions it
  reaches through unmodeled callees; a modeled function inlined into its
  caller's model (`request_build`, `wait_for_work`, `request_authoring`,
  `reset_view`, `restore_round`) has exactly the reviewed call sites, and
  `put_body` is called only by `propose_block` and `on_body`;
* the regions in which a projected write and the reads that decide it are one
  step: `enter_height`'s resets dominate its `propose`/`restore_round` calls,
  and the `Core` calls of `restore_round` before its view write reach no modeled
  function.

It reuses, and runs first, the checks of `sumeragi_justify_mir.py`
(`permits_fresh_with`), `sumeragi_own_proposal_mir.py`
(`propose`, `request_authoring`, `on_payload_authored`, `propose_block`,
`try_repropose`, the `Core.high_tc`/`Core.build`/`Core.fresh_build` writer
tables and call sites), `sumeragi_learn_mir.py` (`on_verified_tc` and its
`newerTc` closure) and `sumeragi_view_invariant_mir.py` (the `Core.view` writer
inventory and `advance_to`'s `view = w; reset_view()` block). Debug-scope and
storage markers are skipped; cleanup blocks and unwind edges are not interpreted.
"""
from __future__ import annotations

from functools import lru_cache
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported, require  # noqa: E402,F401
import sumeragi_justify_mir as justify  # noqa: E402
import sumeragi_learn_mir as learn  # noqa: E402
import sumeragi_own_proposal_mir as own  # noqa: E402
import sumeragi_signing_trace_mir as trace  # noqa: E402
import sumeragi_view_invariant_mir as view_invariant  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledBuildStateProgram.lean"
MACHINE = common.MACHINE
STRUCTS = own.STRUCTS

# Complete normal-block programs.
PROGRAMS = {
    "aim": ("propose.rs", "aim_proposal"),
    "retry": ("propose.rs", "retry_excluded_high"),
    "retryTc": ("propose.rs", "retry_excluded_high::{closure#0}"),
    "retryHash": ("propose.rs", "retry_excluded_high::{closure#0}::{closure#0}"),
    "retryPermit": ("propose.rs", "retry_excluded_high::{closure#0}::{closure#1}"),
    "requestBuild": ("propose.rs", "request_build"),
    "buildTick": ("propose.rs", "build_tick"),
    "waitForWork": ("propose.rs", "wait_for_work"),
    "built": ("propose.rs", "on_payload_built"),
    "witness": ("propose.rs", "on_control_witness_built"),
    "ready": ("propose.rs", "on_payload_ready"),
    "resetView": ("round.rs", "reset_view"),
    "putBody": ("proposal.rs", "put_body"),
    "wantedBodyHash": ("sync.rs", "wanted_body_hash"),
    "onBody": ("sync.rs", "on_body"),
    "pruneKeep": ("mod.rs", "prune_bodies::{closure#0}"),
}

# Reviewed windows (block labels) of larger functions.
WINDOWS = {
    "enter": ("round.rs", "enter_height", (22, 23, 24, 26, 27, 29, 30, 31, 32, 33, 35, 36, 37, 39, 41,
                                           43, 66, 67, 68, 69, 71, 72)),
    "restore": ("restart.rs", "restore_round", tuple(range(0, 24))),
    "commit": ("round.rs", "commit_height", (34, 35)),
    "prune": ("mod.rs", "prune_bodies", (0, 1, 2)),
    "flush": ("round.rs", "flush_pending_apply", (12, 13, 14)),
}

EQ = ("Eq", "Ne")
ORDER = ("Gt", "Ge", "Lt", "Le")
BOOL = ("false", "true")
OPERATORS = {
    # name: (program, pattern with one group, allowed values or None for a decimal literal)
    "aimOffset": ("aim", r"checked_add\(move _10, const (\d+)_u64\)", None),
    "aimHeight": ("aim", r"_7 = <@Option<u64> as PartialEq>::(eq|ne)\(move _8, move _11\)", ("eq", "ne")),
    "retryDue": ("retry", r"_7 = (Ge|Gt|Le|Lt)\(move _8, move _9\)", ORDER),
    "retryView": ("retryTc", r"_3 = <@Option<u64> as PartialEq>::(eq|ne)\(move _4, move _7\)", ("eq", "ne")),
    "retryHashEq": ("retryHash", r"_0 = <Hash32 as PartialEq>::(eq|ne)\(move _3, copy _4\)", ("eq", "ne")),
    "requestReady": ("requestBuild", r"ready: const (false|true) \}", BOOL),
    "tickScheduled": ("buildTick", r"_5 = (Ge|Gt|Le|Lt)\(move _6, move _7\)", ORDER),
    "tickDeadline": ("buildTick", r"_14 = (Ne|Eq)\(move _15, const core::num::<impl u64>::MAX\)", EQ),
    "tickRequested": ("buildTick", r"_16 = (Ge|Gt|Le|Lt)\(move _17, move _18\)", ORDER),
    "tickIdle": ("buildTick", r"_22 = (Ge|Gt|Le|Lt)\(move _23, move _24\)", ORDER),
    "tickTooLarge": ("buildTick", r"wait_for_work\(copy _1, copy _8, copy _12, const (false|true)\)", BOOL),
    "builtReq": ("built", r"_12 = (Ne|Eq)\(copy _2, copy _5\)", EQ),
    "builtNone": ("built", r"wait_for_work\(copy _1, copy _2, copy _6, const (false|true)\)", BOOL),
    "witnessReq": ("witness", r"_12 = (Ne|Eq)\(copy _2, copy _6\)", EQ),
    "readyRequested": ("ready", r"_14 = (Eq|Ne)\(move _15, copy _2\)", EQ),
    "readyFlag": ("ready", r"\(\*_12\) = const (true|false);", BOOL),
    "readyIdle": ("ready", r"_8 = (Eq|Ne)\(move _9, copy _2\)", EQ),
    "restoreView": ("restore", r"_44 = (Gt|Ge|Lt|Le)\(copy _31, move _45\)", ORDER),
    "enterView": ("enter", r"Core\.view = const (\d+)_u64", None),
}


def _window(text, labels, what):
    lines = {}
    for line in text.splitlines()[1:]:
        m = re.match(r"bb(\d+): ", line)
        require(m, f"{what}: unexpected line {line[:60]}")
        lines[int(m[1])] = line
    require(all(bb in lines for bb in labels), f"{what}: window blocks")
    return "\n".join(lines[bb] for bb in labels)


def programs(mir):
    out = {alias: common.program(mir, MACHINE + path, name, None, STRUCTS)
           for alias, (path, name) in PROGRAMS.items()}
    # The driver supplies (now, height, floor). Pin the height operand's position and type.
    common.find(mir, MACHINE + "propose.rs", "aim_proposal", "_1: &mut Core, _2: u64, _3: u64, _4: u64")
    # rustc prints only the two source variables for this three-field closure.
    # Its three disjoint captures have distinct types. Check the sole borrowed hash
    # comes from the requested argument (_18 = &_2 at bb6) as well as the closure's
    # three corresponding typed reads in retryTc.
    _, params, _, body = common.find(mir, MACHINE + "propose.rs", "retry_excluded_high",
                                     "_1: &mut Core, _2: Hash32")
    types, _, _ = common.parse(params, body, "retry_excluded_high")
    require([k for k, t in types.items() if t == "&types::Hash32"] == ["_18"],
            "retry hash capture")
    # The retry compares with the promoted Idle discriminant. Unequal discriminants
    # return false. Equal Idle discriminants go directly to true without payload reads.
    require(common.layout(mir, "LocalParams").get("fetch_retry") == 7, "retry fetch delay")
    promoted = re.findall(
        r"^const propose::<impl at " + re.escape(MACHINE + "propose.rs") +
        r":\d+:\d+: \d+:\d+>::retry_excluded_high::promoted\[0\]: &Build = \{\n(.*?)\n\}",
        mir, re.M | re.S)
    require(len(promoted) == 1, "retry Idle promotion")
    out["retryIdle"] = promoted[0]
    out["retryEq"] = _window(common.program(mir, MACHINE + "mod.rs", "eq",
                                           "_1: &Build, _2: &Build", STRUCTS),
                            (0, 1, 2, 3, 18), "Build::eq with Idle")
    for alias, (path, name, labels) in WINDOWS.items():
        out[alias] = _window(common.program(mir, MACHINE + path, name, None, STRUCTS), labels, name)
    return out


# ---------------------------------------------------------------------------
# Writer inventory

# Every assignment, drop or mutable loan of `Core.view` (one write per writer).
VIEW_WRITES = [
    "restart.rs::restore_round | Core.view = copy _;",
    "round.rs::enter_height | Core.view = const 0_u64;",
    "timeout.rs::advance_to | Core.view = copy _;",
]

# Every assignment, drop or mutable loan of `Core.blocks` and `Core.crypto`.
STORE_WRITES = [
    "proposal.rs::put_body | _ = &mut Core.blocks;",
    "round.rs::flush_pending_apply | _ = &mut Core.blocks;",
    "mod.rs::prune_bodies | _ = &mut Core.blocks;",
]

# The functions that write a projected field, by field, and the model of each.
MODELS = {
    "propose": "proposeEffect",
    "aim_proposal": "aimProposal",
    "retry_excluded_high": "retryExcludedHigh",
    "request_build": "requestBuild",
    "build_tick": "buildTick",
    "wait_for_work": "waitForWork",
    "on_payload_built": "onPayloadBuilt",
    "on_payload_ready": "onPayloadReady",
    "on_control_witness_built": "onControlWitnessBuilt",
    "request_authoring": "authoringEffect",
    "on_payload_authored": "authoredEffect",
    "try_repropose": "reproposeEffect",
    "propose_block": "blockEffect",
    "commit_height": "commitClear",
    "reset_view": "resetView",
    "advance_to": "advanceTo",
    "enter_height": "enterHeight",
    "restore_round": "restoreRound",
    "on_verified_tc": "storeTc",
}
# Modeled functions that write no projected field: they decide which modeled callee runs.
DISPATCHERS = {"build_tick", "try_repropose", "retry_excluded_high"}

# The values `Core::blank` stores (after resolving the aggregate's operands).
BLANK = {
    "view": "const 0_u64",
    "build": "Build::Idle",
    "fresh_build": "@Option::<FreshBuild>::None",
    "high_tc": "@Option::<TimeoutCert>::None",
    "blocks": "BTreeMap::<Hash32, AvailableBody>::new()",
    "crypto": "move _",
}
AGGREGATE_FIELDS = tuple(BLANK)


def _fn_of(row):
    return row.split(" | ", 1)[0].split("::", 1)[1]


@lru_cache(maxsize=2)
def writers(mir):
    """Writer rows of the projected fields; raises on an unlisted writer."""
    view = own._field_writers(mir, "Core", "Core", ("view",))
    require(view == VIEW_WRITES, f"Core.view writers {view}")
    inv = view_invariant.inventory(mir)
    require({f for f, e in inv.items() if "write Core.view" in e} == {_fn_of(r) for r in VIEW_WRITES},
            "Core.view writers differ from the view-invariant inventory")
    store = own._field_writers(mir, "Core", "Core", ("blocks", "crypto"))
    require(store == STORE_WRITES, f"Core.blocks/Core.crypto writers {store}")
    build = own._field_writers(mir, "Core", "Core", ("build", "fresh_build"))
    high = own._field_writers(mir, "Core", "Core", ("high_tc",))
    fns = {_fn_of(r) for r in view + build + high}
    require(fns == set(MODELS) - DISPATCHERS, f"projected writers {sorted(fns ^ (set(MODELS) - DISPATCHERS))}")
    return view, build, high, store


@lru_cache(maxsize=2)
def blank(mir):
    """The one `Core` aggregate in the reducer and the values it stores."""
    found = []
    for full, ps, ret, body in common.functions(mir):
        if re.search(r"= Core \{", body):
            found.append(full)
    require(len(found) == 1 and found[0].endswith("::blank"), f"Core aggregates in {found}")
    text = common.program(mir, MACHINE + "restart.rs", "blank", None, STRUCTS)
    rows = [st.strip() for line in text.splitlines()[1:] for st in line.split(": ", 1)[1].split("; ")]
    agg = [r for r in rows if re.search(r"= Core \{", r)]
    require(len(agg) == 1, "Core::blank aggregate")
    values = {}
    for field in AGGREGATE_FIELDS:
        m = re.search(rf"\b{field}: ((?:move|copy|const) [^,}}]+)", agg[0])
        require(m, f"Core::blank field {field}")
        value = m[1]
        if local := re.fullmatch(r"move (_\d+)", value):
            defs = [r for r in rows if r.startswith(local[1] + " = ")]
            require(len(defs) == 1, f"Core::blank {field} operand")
            value = re.sub(r" => bb\d+;?$", "", defs[0].split(" = ", 1)[1]).removesuffix(";")
        values[field] = re.sub(r"_\d+", "_", value) if field == "crypto" else value
    require(values == BLANK, f"Core::blank values {values}")
    return values


# ---------------------------------------------------------------------------
# Modeled call graph and regions

# For each modeled function, the modeled functions it reaches through unmodeled callees.
MODELED_CALLS = {
    "propose": {"propose_block", "request_build"},
    "aim_proposal": set(),
    "retry_excluded_high": {"request_build"},
    "request_build": set(),
    "build_tick": {"request_build", "wait_for_work"},
    "wait_for_work": {"request_build"},
    "on_payload_built": {"wait_for_work"},
    "on_payload_ready": {"request_build"},
    "on_control_witness_built": {"request_authoring"},
    "request_authoring": set(),
    "on_payload_authored": {"propose_block"},
    "try_repropose": {"propose_block"},
    "propose_block": {"advance_to", "commit_height", "on_verified_tc"},
    "commit_height": {"enter_height"},
    "reset_view": set(),
    "advance_to": {"propose", "reset_view"},
    "enter_height": {"propose", "reset_view", "restore_round"},
    "restore_round": {"advance_to", "commit_height", "on_verified_tc", "propose"},
    "on_verified_tc": {"advance_to", "commit_height"},
}
# Reached through an unmodeled callee after the function's own projected writes:
# `propose_block` (bb2/bb4, then `send_proposal`), `on_verified_tc` (bb7, then `on_qc` at
# bb31), `restore_round` (bb19/bb23, then `timeout_insert`, `try_commit`, `pool_insert`).
LATE = {"propose_block", "on_verified_tc", "restore_round"}

# Modeled functions inlined into their callers' models, with every call site.
INLINED = {
    "request_build": ["build_tick", "build_tick", "on_payload_ready", "propose", "retry_excluded_high", "wait_for_work"],
    "wait_for_work": ["build_tick", "on_payload_built", "on_payload_built"],
    "request_authoring": ["on_control_witness_built"],
    "reset_view": ["advance_to", "enter_height"],
    "restore_round": ["enter_height"],
}

# Every call site of `put_body`, the one inserting writer of `Core.blocks`: `propose_block`
# (key `AvailableBody::hash(&block, crypto)`, own-proposal template) and `on_body` (key
# `wanted_body_hash(&block)`, template here).
PUT_BODY_CALLERS = ["on_body", "propose_block"]

# `restore_round`'s blocks up to its view write (bb23) and the Core calls in them.
RESTORE_REGION = tuple(range(0, 23))
RESTORE_CALLS = {"cache_cert_qc", "halt", "record_matches_tip", "signer"}


def _modeled_reach(info, f):
    out, seen, todo = set(), set(), sorted(info[f][2])
    while todo:
        g = todo.pop()
        if g in seen:
            continue
        seen.add(g)
        require(g in info, f"unknown Core item {g}")
        if g in MODELS:
            out.add(g)
            continue
        todo.extend(sorted(info[g][2]))
    return out


def _core_calls(blocks, labels):
    out = set()
    for bb in labels:
        require(bb in blocks and not blocks[bb][0], f"normal block bb{bb}")
        for row in blocks[bb][1]:
            call = trace._call(row)
            if call and (m := view_invariant.CORE_METHOD.fullmatch(call[0])):
                out.add(m[1])
            require("{closure@" not in row, f"closure in region bb{bb}")
    return out


def _reachable_avoiding(blocks, start, avoid):
    seen, todo = {start}, [start]
    while todo:
        bb = todo.pop()
        for t in view_invariant._successors(blocks, bb):
            if t not in seen and t not in avoid:
                require(t in blocks and not blocks[t][0], f"normal block bb{t}")
                seen.add(t)
                todo.append(t)
    return seen


@lru_cache(maxsize=2)
def calls(mir):
    """Check the modeled call graph, the inlined call sites and the step regions."""
    info = view_invariant.graph(mir)
    reach = {}
    for f in sorted(MODELS):
        require(f in info, f"missing modeled function {f}")
        reach[f] = _modeled_reach(info, f)
        direct = info[f][2] & set(MODELS)
        if f not in LATE:
            require(reach[f] == direct, f"{f} reaches modeled {sorted(reach[f] - direct)} through unmodeled calls")
    require(reach == MODELED_CALLS, f"modeled calls { {f: sorted(v) for f, v in reach.items() if v != MODELED_CALLS.get(f)} }")
    for target, expected in INLINED.items():
        sites = sorted(f for f, _, _, _ in view_invariant.callers(mir, target))
        require(sites == expected, f"{target} call sites {sites}")
    sites = sorted(f for f, _, _, _ in view_invariant.callers(mir, "put_body"))
    require(sites == PUT_BODY_CALLERS, f"put_body call sites {sites}")
    # restore_round: the Core calls before its view write reach no modeled function.
    blocks = info["restore_round"][1]
    region = _core_calls(blocks, RESTORE_REGION)
    require(region == RESTORE_CALLS, f"restore_round region calls {sorted(region)}")
    for g in region:
        require(not _modeled_reach(info, g), f"restore_round region call {g} reaches a modeled function")
    # enter_height: bb22 (view = 0; reset_view) dominates bb41 (high_tc = None), which
    # dominates the propose (bb71) and restore_round (bb72) calls.
    blocks = info["enter_height"][1]
    require(41 not in _reachable_avoiding(blocks, 0, {22}), "enter_height reaches bb41 around bb22")
    around = _reachable_avoiding(blocks, 0, {41})
    require(71 not in around and 72 not in around, "enter_height reaches propose/restore_round around bb41")
    # leader_eligible (read before every projected write it guards) reaches no modeled function.
    require(not _modeled_reach(info, "leader_eligible"), "leader_eligible reaches a modeled function")
    return {f: sorted(v) for f, v in sorted(reach.items())}


# ---------------------------------------------------------------------------
# Extraction

def extracted(mir):
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = own.extract(actual[owner], pattern, name, choices)
    view, build, high, store = writers(mir)
    actual["writers"] = "\n".join(view + build + high + store)
    actual["calls"] = "\n".join(f"{f} | {' '.join(v)}" for f, v in calls(mir).items())
    actual["blank"] = "\n".join(f"{k} | {v}" for k, v in blank(mir).items())
    return actual, ops


@lru_cache(maxsize=2)
def reused(mir):
    """Run the reused translators' checks; return the `advance_to` guard they read."""
    justify.generate(mir)  # TimeoutCert::permits_fresh_with
    own.generate(mir)
    learn.generate(mir)
    rel, _sites, _entry, _routes = view_invariant.checked(mir)
    return rel["advance"]


# Reviewed normal blocks, windows and inventories. `@name` marks a value read from the MIR.
EXPECTED = {
    'aim': """()
bb0: _6 = &Core.halted; _5 = @Option::<HaltReason>::is_some(move _6) => bb1;
bb1: switchInt(move _5) -> [0: bb2, otherwise: bb14];
bb2: _10 = copy (Core.tip.0: u64); _9 = core::num::<impl u64>::checked_add(move _10, const @aimOffset_u64) => bb3;
bb3: _8 = &_9; _12 = @Option::<u64>::Some(copy _3); _11 = &_12; _7 = <@Option<u64> as PartialEq>::@aimHeight(move _8, move _11) => bb4;
bb4: switchInt(move _7) -> [0: bb5, otherwise: bb14];
bb5: _14 = &mut Core.pm; _16 = copy Core.now; _15 = <u64 as std::cmp::Ord>::max(move _16, copy _2) => bb6;
bb6: _13 = Pacemaker::aim(move _14, move _15, copy _4) => bb7;
bb7: _17 = copy Core.awaiting; switchInt(move _17) -> [0: bb8, otherwise: bb14];
bb8: _19 = discriminant(Core.build); switchInt(move _19) -> [1: bb10, otherwise: bb9];
bb9: _18 = const false; goto -> bb11;
bb10: _18 = const true; goto -> bb11;
bb11: switchInt(move _18) -> [0: bb14, otherwise: bb12];
bb12: _21 = &Core.pm; _22 = copy Core.t_enter; _23 = copy ((Core.cfg.2: types::ChainParams).0: u64); _20 = Pacemaker::propose_time(move _21, move _22, move _23) => bb13;
bb13: _24 = Build::Scheduled(copy _20); Core.build = move _24; goto -> bb14;
bb14: return;""",
    'retry': """()
bb0: _3 = copy Core.repropose; switchInt(move _3) -> [0: bb9, otherwise: bb1];
bb1: _5 = &Core.build; _6 = const machine::propose::<impl machine::Core>::retry_excluded_high::promoted[0]; _4 = <Build as PartialEq>::eq(move _5, move _6) => bb2;
bb2: switchInt(move _4) -> [0: bb9, otherwise: bb3];
bb3: _8 = copy Core.now; _10 = copy Core.t_enter; _11 = copy (Core.local.7: u64); _9 = core::num::<impl u64>::saturating_add(move _10, move _11) => bb4;
bb4: _7 = @retryDue(move _8, move _9); switchInt(move _7) -> [0: bb9, otherwise: bb5];
bb5: _14 = &Core.high_tc; _13 = @Option::<TimeoutCert>::as_ref(move _14) => bb6;
bb6: _16 = &Core.view; _17 = &Core.alternate_tc; _18 = &_2; _15 = {closure retry_excluded_high::{closure#0}} { self: move _16, hash: move _17 }; _12 = @Option::<&TimeoutCert>::is_some_and::<{closure retry_excluded_high::{closure#0}}>(move _13, move _15) => bb7;
bb7: switchInt(move _12) -> [0: bb9, otherwise: bb8];
bb8: _19 = propose::<impl Core>::request_build(copy _1) => bb9;
bb9: return;""",
    'retryTc': """bool
bb0: _6 = copy TimeoutCert.view; _5 = core::num::<impl u64>::checked_add(move _6, const 1_u64) => bb1;
bb1: _4 = &_5; _16 = no_retag copy (_1.0: &u64); _9 = copy (*_16); _8 = @Option::<u64>::Some(move _9); _7 = &_8; _3 = <@Option<u64> as PartialEq>::@retryView(move _4, move _7) => bb2;
bb2: switchInt(move _3) -> [0: bb7, otherwise: bb3];
bb3: _12 = &TimeoutCert.high_pqc; _11 = @Option::<Qc>::as_ref(move _12) => bb4;
bb4: _17 = no_retag copy (_1.2: &types::Hash32); _13 = {closure retry_excluded_high::{closure#0}::{closure#0}} { hash: copy _17 }; _10 = @Option::<&Qc>::is_some_and::<{closure retry_excluded_high::{closure#0}::{closure#0}}>(move _11, move _13) => bb5;
bb5: switchInt(move _10) -> [0: bb7, otherwise: bb6];
bb6: _18 = no_retag copy (_1.1: &@Option<std::boxed::Box<message::TimeoutCert>>); _14 = @Option::<Box<TimeoutCert>>::as_deref(copy _18) => bb8;
bb7: _0 = const false; goto -> bb9;
bb8: _15 = {closure retry_excluded_high::{closure#0}::{closure#1}} { tc: copy _2 }; _0 = @Option::<&TimeoutCert>::is_some_and::<{closure retry_excluded_high::{closure#0}::{closure#1}}>(move _14, move _15) => bb9;
bb9: return;""",
    'retryHash': """bool
bb0: _3 = &Qc.block_hash; _4 = no_retag copy (_1.0: &types::Hash32); _0 = <Hash32 as PartialEq>::@retryHashEq(move _3, copy _4) => bb1;
bb1: return;""",
    'retryPermit': """bool
bb0: _3 = no_retag copy (_1.0: &message::TimeoutCert); _0 = TimeoutCert::permits_fresh_with(copy _3, copy _2) => bb1;
bb1: return;""",
    'retryIdle': """    let mut _0: &machine::Build;
    let mut _1: machine::Build;

    bb0: {
        _1 = Build::Idle;
        _0 = &_1;
        return;
    }""",
    'retryEq': """bb0: _3 = discriminant((*_1)); _4 = discriminant((*_2)); _5 = Eq(copy _3, copy _4); switchInt(move _5) -> [0: bb2, otherwise: bb1];
bb1: _6 = (copy _1, copy _2); _38 = no_retag copy (_6.0: &machine::Build); _10 = discriminant((*_38)); switchInt(move _10) -> [1: bb4, 2: bb5, 3: bb6, 0: bb3, otherwise: bb19];
bb2: _0 = const false; goto -> bb18;
bb3: _0 = const true; goto -> bb18;
bb18: return;""",
    'requestBuild': """()
bb0: _5 = &(*_1); _4 = propose::<impl Core>::leader_eligible(move _5) => bb1;
bb1: _3 = &_4; _2 = @Option::<Me>::is_none(move _3) => bb2;
bb2: switchInt(move _2) -> [0: bb3, otherwise: bb4];
bb3: _8 = &mut Core.pm; _9 = copy Core.now; _10 = copy ((Core.cfg.2: types::ChainParams).2: u64); _7 = Pacemaker::begin_build(move _8, move _9, move _10) => bb5;
bb4: _6 = Build::Idle; Core.build = move _6; goto -> bb13;
bb5: _11 = copy Core.next_req; _13 = copy Core.next_req; _12 = core::num::<impl u64>::saturating_add(move _13, const 1_u64) => bb6;
bb6: Core.next_req = move _12; _17 = copy Core.height; _18 = copy Core.view; _37 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _38 = copy (_37.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _39 = copy _38 as *const () (PtrToPtr); _40 = copy _39 as usize (Transmute); _41 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _42 = BitAnd(copy _40, copy _41); _43 = Eq(copy _42, const 0_usize); assert(copy _43, "misaligned", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _40) success bb14;
bb7: Core.fresh_build = move _14; _26 = &mut Core.out; _28 = copy Core.height; _29 = copy Core.view; _30 = copy ((Core.cfg.2: types::ChainParams).4: u32); _32 = <u32 as TryFrom<u64>>::try_from(copy _7) => bb9;
bb9: _31 = std::result::Result::<u32, TryFromIntError>::unwrap_or(move _32, const core::num::<impl u32>::MAX) => bb10;
bb10: _27 = Action::BuildPayload { req: copy _11, height: move _28, view: move _29, max_bytes: move _30, exec_budget_ms: move _31 }; _25 = @Vec::<Action>::push(move _26, move _27) => bb11;
bb11: _35 = copy Core.now; _36 = copy (Core.local.6: u64); _34 = core::num::<impl u64>::saturating_add(move _35, move _36) => bb12;
bb12: _33 = Build::Requested { req: copy _11, deadline: move _34, ready: const @requestReady }; Core.build = move _33; goto -> bb13;
bb13: return;
bb14: _44 = copy _38 as *const () (PtrToPtr); _45 = copy _44 as usize (Transmute); _46 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _47 = Eq(copy _45, const 0_usize); _48 = BitAnd(copy _47, copy _46); _49 = Not(copy _48); assert(copy _49, "null pointer dereference occurred") success bb15;
bb15: _19 = copy ((*_38).1: types::EpochId); _20 = copy (Core.tip.1: types::Hash32); _21 = copy (Core.tip.2: types::Hash32); _16 = ControlWitnessContext { height: move _17, view: move _18, epoch: move _19, parent_hash: move _20, parent_result: move _21 }; _22 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::None; _23 = @Option::<ProposalAdmission>::None; _24 = @Option::<(BlockHeader, @Option<TimeoutCert>)>::None; _15 = FreshBuild { context: move _16, payload: move _22, admission: move _23, authoring: move _24 }; _14 = @Option::<FreshBuild>::Some(move _15); drop(Core.fresh_build) => bb7;""",
    'buildTick': """()
bb0: _2 = discriminant(Core.build); switchInt(move _2) -> [1: bb3, 2: bb2, 3: bb1, 0: bb8, otherwise: bb9];
bb1: _21 = &((Core.build as IdleWait).1: u64); _23 = copy Core.now; _24 = copy (*_21); _22 = @tickIdle(move _23, move _24); switchInt(move _22) -> [0: bb8, otherwise: bb7];
bb2: _9 = &((Core.build as Requested).0: u64); _11 = &((Core.build as Requested).1: u64); _13 = &((Core.build as Requested).2: bool); _15 = copy (*_11); _14 = @tickDeadline(move _15, const core::num::<impl u64>::MAX); switchInt(move _14) -> [0: bb8, otherwise: bb5];
bb3: _4 = &((Core.build as Scheduled).0: u64); _6 = copy Core.now; _7 = copy (*_4); _5 = @tickScheduled(move _6, move _7); switchInt(move _5) -> [0: bb8, otherwise: bb4];
bb4: _3 = copy ((Core.build as Scheduled).0: u64); _0 = propose::<impl Core>::request_build(copy _1) => bb8;
bb5: _17 = copy Core.now; _18 = copy (*_11); _16 = @tickRequested(move _17, move _18); switchInt(move _16) -> [0: bb8, otherwise: bb6];
bb6: _8 = copy ((Core.build as Requested).0: u64); _10 = copy ((Core.build as Requested).1: u64); _12 = copy ((Core.build as Requested).2: bool); _19 = propose::<impl Core>::wait_for_work(copy _1, copy _8, copy _12, const @tickTooLarge) => bb8;
bb7: _20 = copy ((Core.build as IdleWait).1: u64); _0 = propose::<impl Core>::request_build(copy _1) => bb8;
bb8: return;
bb9: unreachable;""",
    'waitForWork': """()
bb0: _5 = @Option::<FreshBuild>::None; drop(Core.fresh_build) => bb1;
bb1: Core.fresh_build = move _5; switchInt(copy _3) -> [0: bb5, otherwise: bb3];
bb3: switchInt(copy _4) -> [0: bb4, otherwise: bb5];
bb4: _6 = propose::<impl Core>::request_build(copy _1) => bb7;
bb5: _9 = copy Core.now; _10 = copy ((Core.cfg.2: types::ChainParams).1: u64); _8 = core::num::<impl u64>::saturating_add(move _9, move _10) => bb6;
bb6: _7 = Build::IdleWait { req: copy _2, until: move _8 }; Core.build = move _7; goto -> bb7;
bb7: return;""",
    'built': """()
bb0: _50 = const false; _49 = const false; _48 = const false; _47 = const false; _47 = const true; _48 = const true; _4 = copy Core.awaiting; switchInt(move _4) -> [0: bb1, otherwise: bb37];
bb1: _7 = discriminant(Core.build); switchInt(move _7) -> [2: bb2, otherwise: bb37];
bb2: _5 = copy ((Core.build as Requested).0: u64); _6 = copy ((Core.build as Requested).2: bool); _10 = &Core.fresh_build; _9 = @Option::<FreshBuild>::as_ref(move _10) => bb3;
bb3: _11 = discriminant(_9); switchInt(move _11) -> [1: bb4, 0: bb37, otherwise: bb47];
bb4: _8 = copy ((_9 as Some).0: &machine::FreshBuild); _12 = @builtReq(copy _2, copy _5); switchInt(move _12) -> [0: bb5, otherwise: bb37];
bb5: _14 = &FreshBuild.payload; _13 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::is_some(move _14) => bb6;
bb6: switchInt(move _13) -> [0: bb7, otherwise: bb37];
bb7: _16 = &FreshBuild.authoring; _15 = @Option::<(BlockHeader, @Option<TimeoutCert>)>::is_some(move _16) => bb8;
bb8: switchInt(move _15) -> [0: bb9, otherwise: bb37];
bb9: _21 = discriminant(_3); switchInt(move _21) -> [1: bb11, 0: bb10, otherwise: bb47];
bb10: _17 = @Option::<u64>::None; (Core.pm.10: @Option<u64>) = move _17; _18 = propose::<impl Core>::wait_for_work(copy _1, copy _2, copy _6, const @builtNone) => bb48;
bb11: _48 = const false; _50 = const true; _19 = move (((_3 as Some).0: proposal_admission::BuiltPayload).0: bytes::ByteSequence<bytes::shared::SharedBytes<availability::artifact::PayloadDomain>>); _47 = const false; _49 = const true; _20 = move (((_3 as Some).0: proposal_admission::BuiltPayload).1: proposal_admission::ProposalAdmission); _26 = &_19; _25 = ByteSequence::<SharedBytes<PayloadDomain>>::as_slice(move _26) => bb12;
bb12: _24 = PtrMetadata(copy _25); _23 = <u32 as TryFrom<usize>>::try_from(move _24) => bb13;
bb13: _28 = &((Core.cfg.2: types::ChainParams).4: u32); _27 = {closure on_payload_built::{closure#0}} { self: move _28 }; _22 = std::result::Result::<u32, TryFromIntError>::map_or::<bool, {closure on_payload_built::{closure#0}}>(move _23, const true, move _27) => bb14;
bb14: _30 = &_19; _31 = &Core.body_budget; _29 = bytes::shared::<impl ByteSequence<SharedBytes<PayloadDomain>>>::admitted_to(move _30, copy _31) => bb15;
bb15: switchInt(move _29) -> [0: bb26, otherwise: bb16];
bb16: switchInt(copy _22) -> [0: bb18, otherwise: bb17];
bb17: _32 = @Option::<u64>::None; (Core.pm.10: @Option<u64>) = move _32; _33 = propose::<impl Core>::wait_for_work(copy _1, copy _2, copy _6, copy _22) => bb49;
bb18: _36 = &mut Core.fresh_build; _35 = @Option::<FreshBuild>::as_mut(move _36) => bb19;
bb19: _37 = const "original fresh build retained"; _34 = @Option::<&mut FreshBuild>::expect(move _35, move _37) => bb20;
bb20: _50 = const false; _39 = move _19; _38 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::Some(move _39); drop(FreshBuild.payload) => bb21;
bb21: FreshBuild.payload = move _38; _49 = const false; _41 = move _20; _40 = @Option::<ProposalAdmission>::Some(move _41); drop(FreshBuild.admission) => bb23;
bb23: FreshBuild.admission = move _40; _42 = copy FreshBuild.context; _43 = Build::Requested { req: copy _2, deadline: const core::num::<impl u64>::MAX, ready: copy _6 }; Core.build = move _43; _45 = &mut Core.out; _46 = Action::BuildControlWitness { req: copy _2, context: copy _42 }; _44 = @Vec::<Action>::push(move _45, move _46) => bb25;
bb25: _49 = const false; _50 = const false; _51 = discriminant(_3); switchInt(move _51) -> [1: bb29, 0: bb29, otherwise: bb47];
bb26: drop(_20) => bb27;
bb27: _49 = const false; drop(_19) => bb28;
bb28: _50 = const false; goto -> bb37;
bb29: return;
bb31: switchInt(copy _48) -> [0: bb34, otherwise: bb36];
bb34: switchInt(copy _47) -> [0: bb29, otherwise: bb35];
bb35: drop((((_3 as Some).0: proposal_admission::BuiltPayload).1: proposal_admission::ProposalAdmission)) => bb29;
bb36: drop((((_3 as Some).0: proposal_admission::BuiltPayload).0: bytes::ByteSequence<bytes::shared::SharedBytes<availability::artifact::PayloadDomain>>)) => bb34;
bb37: _52 = discriminant(_3); switchInt(move _52) -> [1: bb31, 0: bb29, otherwise: bb47];
bb47: unreachable;
bb48: goto -> bb37;
bb49: goto -> bb26;""",
    'witness': """()
bb0: _5 = copy Core.awaiting; switchInt(move _5) -> [0: bb1, otherwise: bb14];
bb1: _7 = discriminant(Core.build); switchInt(move _7) -> [2: bb2, otherwise: bb14];
bb2: _6 = copy ((Core.build as Requested).0: u64); _10 = &mut Core.fresh_build; _9 = @Option::<FreshBuild>::as_mut(move _10) => bb3;
bb3: _11 = discriminant(_9); switchInt(move _11) -> [1: bb4, 0: bb14, otherwise: bb15];
bb4: _8 = move ((_9 as Some).0: &mut machine::FreshBuild); _12 = @witnessReq(copy _2, copy _6); switchInt(move _12) -> [0: bb5, otherwise: bb14];
bb5: _14 = &FreshBuild.payload; _13 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::is_none(move _14) => bb6;
bb6: switchInt(move _13) -> [0: bb7, otherwise: bb14];
bb7: _16 = &_3; _17 = &FreshBuild.context; _15 = <ControlWitnessContext as PartialEq>::ne(move _16, move _17) => bb8;
bb8: switchInt(move _15) -> [0: bb9, otherwise: bb14];
bb9: _20 = &mut Core.fresh_build; _19 = @Option::<FreshBuild>::as_mut(move _20) => bb10;
bb10: _21 = const "original request retained"; _18 = @Option::<&mut FreshBuild>::expect(move _19, move _21) => bb11;
bb11: _24 = &mut FreshBuild.payload; _23 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::take(move _24) => bb12;
bb12: _25 = const "original nonempty payload"; _22 = @Option::<ByteSequence<SharedBytes<PayloadDomain>>>::expect(move _23, move _25) => bb13;
bb13: _26 = propose::<impl Core>::request_authoring(copy _1, copy _2, copy _22, copy _4) => bb14;
bb14: return;
bb15: unreachable;""",
    'ready': """()
bb0: _3 = copy Core.awaiting; switchInt(move _3) -> [0: bb1, otherwise: bb6];
bb1: _4 = &mut Core.build; _5 = discriminant((*_4)); switchInt(move _5) -> [2: bb2, 3: bb3, otherwise: bb6];
bb2: _10 = &mut (((*_4) as Requested).0: u64); _11 = &_10; _12 = &mut (((*_4) as Requested).2: bool); _13 = &_12; _16 = no_retag copy (*_11); _15 = copy (*_16); _14 = @readyRequested(move _15, copy _2); switchInt(move _14) -> [0: bb6, otherwise: bb5];
bb3: _6 = &mut (((*_4) as IdleWait).0: u64); _7 = &_6; _17 = no_retag copy (*_7); _9 = copy (*_17); _8 = @readyIdle(move _9, copy _2); switchInt(move _8) -> [0: bb6, otherwise: bb4];
bb4: _0 = propose::<impl Core>::request_build(copy _1) => bb6;
bb5: (*_12) = const @readyFlag; goto -> bb6;
bb6: return;""",
    'resetView': """()
bb0: _2 = copy Core.now; Core.t_enter = move _2; _3 = @Option::<u64>::None; Core.t_prop = move _3; _4 = @Option::<u64>::None; Core.t_body = move _4; Core.asked = const false; Core.manifest_hint = const false; _5 = copy Core.hint; Core.stage = move _5; _6 = @Option::<u64>::None; Core.t_ready = move _6; _7 = @Option::<u64>::None; Core.t_pqc = move _7; _8 = @Option::<u64>::None; Core.t_lastvote = move _8; _9 = @Option::<Retx>::None; _10 = @Option::<Retx>::None; Core.retx = [move _9, move _10]; _11 = Build::Idle; Core.build = move _11; _12 = @Option::<FreshBuild>::None; drop(Core.fresh_build) => bb1;
bb1: Core.fresh_build = move _12; Core.repropose = const false; _13 = @Option::<Hash32>::None; Core.resend_recorded = move _13; _14 = @Option::<(Hash32, ProposalAdmission)>::None; drop(Core.proposal_admission) => bb3;
bb3: Core.proposal_admission = move _14; _15 = @Option::<ProposalRecovery>::None; Core.proposal_recovery = move _15; _16 = @Option::<u64>::None; Core.proposal_sent_at = move _16; _18 = &mut Core.repushed; _17 = BTreeSet::<u32>::clear(move _18) => bb5;
bb5: _20 = &mut Core.request_pushed; _19 = BTreeSet::<types::PublicKey>::clear(move _20) => bb6;
bb6: return;""",
    'putBody': """()
bb0: _18 = const false; _18 = const true; _5 = &Core.blocks; _6 = &_2; _4 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _5, copy _6) => bb1;
bb1: switchInt(move _4) -> [0: bb3, otherwise: bb2];
bb2: drop(_3) => bb9;
bb3: _8 = &mut Core.out; _11 = &_3; _10 = <AvailableBody as Clone>::clone(move _11) => bb4;
bb4: _9 = Action::StoreBody { block: move _10 }; _7 = @Vec::<Action>::push(move _8, move _9) => bb5;
bb5: _13 = &mut Core.wants; _14 = &_2; _12 = BTreeMap::<Hash32, Want>::remove::<Hash32>(move _13, copy _14) => bb6;
bb6: drop(_12) => bb7;
bb7: _16 = &mut Core.blocks; _18 = const false; _17 = move _3; _15 = BTreeMap::<Hash32, AvailableBody>::insert(move _16, copy _2, move _17) => bb8;
bb8: drop(_15) => bb9;
bb9: return;""",
    'wantedBodyHash': """@Option<Hash32>
bb0: _26 = no_retag copy Core.crypto; _27 = copy (_26.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _4 = &(*_27); _3 = AvailableBody::hash(copy _2, copy _4) => bb1;
bb1: _7 = &Core.wants; _8 = &_3; _6 = BTreeMap::<Hash32, Want>::get::<Hash32>(move _7, copy _8) => bb2;
bb2: _5 = <@Option<&Want> as Try>::branch(move _6) => bb3;
bb3: _9 = discriminant(_5); switchInt(move _9) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _10 = copy ((_5 as Continue).0: &machine::Want); _13 = AvailableBody::header(copy _2) => bb7;
bb6: _0 = <@Option<Hash32> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb19;
bb7: _12 = copy ((*_13).2: u64); _14 = copy ((*_10).0: u64); _11 = Ne(move _12, move _14); switchInt(move _11) -> [0: bb8, otherwise: bb17];
bb8: _16 = &Core.body_budget; _15 = AvailableBody::admitted_to(copy _2, copy _16) => bb9;
bb9: switchInt(move _15) -> [0: bb17, otherwise: bb10];
bb10: _20 = AvailableBody::source(copy _2) => bb11;
bb11: _19 = AvailabilitySource::instance(copy _20) => bb12;
bb12: _18 = &_19; _21 = &Core.instance; _17 = <Hash32 as PartialEq>::ne(move _18, move _21) => bb13;
bb13: switchInt(move _17) -> [0: bb14, otherwise: bb17];
bb14: _24 = copy ((*_10).0: u64); _23 = Core::config(copy _1, move _24) => bb15;
bb15: _25 = {closure wanted_body_hash::{closure#0}} { block: copy _2 }; _22 = @Option::<&HeightConfig>::is_none_or::<{closure wanted_body_hash::{closure#0}}>(move _23, move _25) => bb16;
bb16: switchInt(move _22) -> [0: bb18, otherwise: bb17];
bb17: _0 = @Option::<Hash32>::None; goto -> bb19;
bb18: _0 = @Option::<Hash32>::Some(copy _3); goto -> bb19;
bb19: return;""",
    'onBody': """()
bb0: _11 = const false; _11 = const true; _5 = &(*_1); _6 = &_2; _4 = machine::sync::<impl Core>::wanted_body_hash(move _5, copy _6) => bb1;
bb1: _7 = discriminant(_4); switchInt(move _7) -> [1: bb2, 0: bb3, otherwise: bb9];
bb2: _3 = copy ((_4 as Some).0: types::Hash32); _11 = const false; _9 = move _2; _8 = proposal::<impl Core>::put_body(copy _1, copy _3, move _9) => bb4;
bb3: drop(_2) => bb5;
bb4: _10 = machine::sync::<impl Core>::after_body(copy _1, copy _3) => bb10;
bb5: return;
bb9: unreachable;
bb10: goto -> bb5;""",
    'pruneKeep': """bool
bb0: _5 = no_retag copy ((*_1).0: &@Vec<types::Hash32>); _4 = <@Vec<Hash32> as Deref>::deref(copy _5) => bb1;
bb1: _0 = core::slice::<impl [Hash32]>::contains(copy _4, copy _2) => bb2;
bb2: return;""",
    'enter': """bb22: Core.hint = move _42; Core.awaiting = const false; Core.height = copy _2; Core.view = const @enterView_u64; _46 = round::<impl Core>::reset_view(copy _1) => bb23;
bb23: Core.late_entry = copy _3; _47 = @Option::<u64>::None; Core.timeout_view = move _47; _48 = @Option::<machine::Held>::None; drop(Core.proposal) => bb24;
bb24: Core.proposal = move _48; _49 = <Mine as Default>::default() => bb26;
bb26: drop(Core.mine) => bb27;
bb27: Core.mine = move _49; _51 = &mut Core.control_received; _50 = BTreeMap::<types::PublicKey, u64>::clear(move _51) => bb29;
bb29: _53 = &mut Core.answered; _52 = BTreeSet::<(u64, u32)>::clear(move _53) => bb30;
bb30: _56 = &HeightConfig.committee; _55 = Committee::n(move _56) => bb31;
bb31: _54 = Pools::new(move _55) => bb32;
bb32: drop(Core.votes) => bb33;
bb33: Core.votes = move _54; _104 = const true; _58 = @Option::<TimeoutVote>::None; _60 = &HeightConfig.committee; _59 = Committee::n(move _60) => bb35;
bb35: _104 = const false; _57 = std::vec::from_elem::<@Option<TimeoutVote>>(move _58, move _59) => bb36;
bb36: _104 = const false; drop(Core.timeouts) => bb37;
bb37: Core.timeouts = move _57; _61 = @Option::<Qc>::None; drop(Core.high_pqc) => bb39;
bb39: Core.high_pqc = move _61; _62 = @Option::<TimeoutCert>::None; drop(Core.high_tc) => bb41;
bb41: Core.high_tc = move _62; _63 = @Option::<Box<TimeoutCert>>::None; drop(Core.alternate_tc) => bb43;
bb43: Core.alternate_tc = move _63; _65 = &mut Core.exec; _64 = BTreeMap::<Hash32, ExecState>::clear(move _65) => bb45;
bb66: _103 = const true; _93 = &Core.halted; _92 = @Option::<HaltReason>::is_some(move _93) => bb67;
bb67: switchInt(move _92) -> [0: bb69, otherwise: bb68];
bb68: drop(_91) => bb75;
bb69: _94 = discriminant(_91); switchInt(move _94) -> [0: bb71, 1: bb72, otherwise: bb70];
bb71: _0 = propose::<impl Core>::propose(copy _1) => bb100;
bb72: _103 = const false; _95 = move ((_91 as Some).0: safety::SafetyRecord); _0 = restart::<impl Core>::restore_round(copy _1, copy _95) => bb101;""",
    'restore': """bb0: _137 = const false; _136 = const false; _134 = const false; _135 = const false; _137 = const true; _4 = &(*_1); _5 = &_2; _3 = restart::<impl Core>::record_matches_tip(move _4, copy _5) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _10 = &(*_1); _9 = Core::signer(move _10) => bb4;
bb3: _7 = HaltReason::SafetyRecordInconsistent; _6 = Core::halt(copy _1, move _7) => bb86;
bb4: _11 = discriminant(_9); switchInt(move _11) -> [1: bb5, 0: bb69, otherwise: bb12];
bb5: _8 = copy ((_9 as Some).0: machine::Me); _15 = &SafetyRecord.lock; _14 = @Option::<Qc>::iter(move _15) => bb6;
bb6: _17 = &SafetyRecord.parent_commit_qc; _16 = @Option::<Qc>::iter(move _17) => bb7;
bb7: _13 = <std::option::Iter<'_, Qc> as Iterator>::chain::<std::option::Iter<'_, Qc>>(move _14, move _16) => bb8;
bb8: _12 = <std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as IntoIterator>::into_iter(move _13) => bb9;
bb9: _18 = move _12; goto -> bb10;
bb10: _20 = &mut _18; _19 = <std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as Iterator>::next(copy _20) => bb11;
bb11: _21 = discriminant(_19); switchInt(move _21) -> [0: bb14, 1: bb13, otherwise: bb12];
bb12: unreachable;
bb13: _22 = copy ((_19 as Some).0: &message::Qc); _23 = Core::cache_cert_qc(copy _1, copy _22) => bb87;
bb14: _24 = &SafetyRecord.high_tc; _25 = discriminant((*_24)); switchInt(move _25) -> [1: bb15, 0: bb17, otherwise: bb12];
bb15: _26 = &(((*_24) as Some).0: message::TimeoutCert); _133 = no_retag copy Core.crypto; _139 = copy (_133.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _28 = &(*_139); _27 = TimeoutCert::digest(copy _26, copy _28) => bb16;
bb16: _30 = &mut Core.cert_cache; _29 = CertCache::insert(move _30, copy _27) => bb88;
bb17: _32 = &_2; _31 = SafetyRecord::resume_view(move _32) => bb18;
bb18: _34 = &mut Core.high_pqc; _35 = &SafetyRecord.lock; _33 = <@Option<Qc> as Clone>::clone_from(move _34, copy _35) => bb19;
bb19: _37 = &mut Core.high_tc; _38 = &SafetyRecord.high_tc; _36 = <@Option<TimeoutCert> as Clone>::clone_from(move _37, copy _38) => bb20;
bb20: _40 = &mut Core.alternate_tc; _41 = &SafetyRecord.alternate_tc; _39 = <@Option<Box<TimeoutCert>> as Clone>::clone_from(move _40, copy _41) => bb21;
bb21: _43 = &_2; _42 = SafetyRecord::timeout_view(move _43) => bb22;
bb22: Core.timeout_view = move _42; _45 = copy Core.view; _44 = @restoreView(copy _31, move _45); switchInt(move _44) -> [0: bb27, otherwise: bb23];
bb23: Core.view = copy _31; _47 = &Core.topo; _46 = Topology::round(move _47, copy _31) => bb24;""",
    'commit': """bb34: _71 = @Option::<Retx>::None; _72 = @Option::<Retx>::None; Core.retx = [move _71, move _72]; _73 = Build::Idle; Core.build = move _73; _74 = @Option::<FreshBuild>::None; drop(Core.fresh_build) => bb35;
bb35: Core.fresh_build = move _74; _76 = &mut Core.control_received; _75 = BTreeMap::<types::PublicKey, u64>::clear(move _76) => bb37;""",
    'prune': """bb0: _3 = &(*_1); _2 = Core::needed_bodies(move _3, const true) => bb1;
bb1: _5 = &mut Core.blocks; _7 = &_2; _6 = {closure prune_bodies::{closure#0}} { keep: move _7 }; _4 = BTreeMap::<Hash32, AvailableBody>::retain::<{closure prune_bodies::{closure#0}}>(move _5, move _6) => bb2;
bb2: _9 = &(*_1); _8 = Core::needed_bodies(move _9, const false) => bb3;""",
    'flush': """bb12: _25 = &mut Core.pending_apply; _24 = VecDeque::<PendingApply>::pop_front(move _25) => bb13;
bb13: _26 = discriminant(_24); switchInt(move _26) -> [1: bb14, 0: bb20, otherwise: bb26];
bb14: _41 = const true; _23 = move ((_24 as Some).0: machine::PendingApply); _29 = &mut Core.blocks; _30 = &(_23.1: types::Hash32); _28 = BTreeMap::<Hash32, AvailableBody>::remove::<Hash32>(move _29, copy _30) => bb15;""",
    'writers': """restart.rs::restore_round | Core.view = copy _;
round.rs::enter_height | Core.view = const 0_u64;
timeout.rs::advance_to | Core.view = copy _;
propose.rs::propose | Core.build = move _;
propose.rs::aim_proposal | Core.build = move _;
propose.rs::request_build | Core.build = move _;
propose.rs::request_build | Core.fresh_build = move _;
propose.rs::request_build | Core.fresh_build = move _;
propose.rs::request_build | Core.build = move _;
propose.rs::request_build | drop(Core.fresh_build);
propose.rs::on_payload_built | _ = &mut Core.fresh_build;
propose.rs::on_payload_built | Core.build = move _;
propose.rs::wait_for_work | drop(Core.fresh_build);
propose.rs::wait_for_work | Core.fresh_build = move _;
propose.rs::wait_for_work | Core.fresh_build = move _;
propose.rs::wait_for_work | Core.build = move _;
propose.rs::on_control_witness_built | _ = &mut Core.fresh_build;
propose.rs::on_control_witness_built | _ = &mut Core.fresh_build;
propose.rs::on_payload_ready | _ = &mut Core.build;
propose.rs::request_authoring | Core.build = move _;
propose.rs::request_authoring | _ = &mut Core.fresh_build;
propose.rs::on_payload_authored | _ = &mut Core.fresh_build;
propose.rs::on_payload_authored | _ = &mut Core.fresh_build;
propose.rs::on_payload_authored | drop(Core.fresh_build);
propose.rs::on_payload_authored | Core.fresh_build = move _;
propose.rs::on_payload_authored | Core.fresh_build = move _;
propose.rs::on_payload_authored | Core.build = move _;
propose.rs::propose_block | Core.build = move _;
propose.rs::propose_block | drop(Core.fresh_build);
propose.rs::propose_block | Core.fresh_build = move _;
propose.rs::propose_block | Core.fresh_build = move _;
round.rs::commit_height | Core.build = move _;
round.rs::commit_height | drop(Core.fresh_build);
round.rs::commit_height | Core.fresh_build = move _;
round.rs::commit_height | Core.fresh_build = move _;
round.rs::reset_view | Core.build = move _;
round.rs::reset_view | drop(Core.fresh_build);
round.rs::reset_view | Core.fresh_build = move _;
round.rs::reset_view | Core.fresh_build = move _;
restart.rs::restore_round | _ = &mut Core.high_tc;
round.rs::enter_height | drop(Core.high_tc);
round.rs::enter_height | Core.high_tc = move _;
round.rs::enter_height | Core.high_tc = move _;
timeout.rs::on_verified_tc | _ = &mut Core.high_tc;
proposal.rs::put_body | _ = &mut Core.blocks;
round.rs::flush_pending_apply | _ = &mut Core.blocks;
mod.rs::prune_bodies | _ = &mut Core.blocks;""",
    'calls': """advance_to | propose reset_view
aim_proposal |\x20
build_tick | request_build wait_for_work
commit_height | enter_height
enter_height | propose reset_view restore_round
on_control_witness_built | request_authoring
on_payload_authored | propose_block
on_payload_built | wait_for_work
on_payload_ready | request_build
on_verified_tc | advance_to commit_height
propose | propose_block request_build
propose_block | advance_to commit_height on_verified_tc
request_authoring | 
request_build | 
reset_view | 
restore_round | advance_to commit_height on_verified_tc propose
retry_excluded_high | request_build
try_repropose | propose_block
wait_for_work | request_build""",
    'blank': """view | const 0_u64
build | Build::Idle
fresh_build | @Option::<FreshBuild>::None
high_tc | @Option::<TimeoutCert>::None
blocks | BTreeMap::<Hash32, AvailableBody>::new()
crypto | move _""",
}

LEAN_OPS = common.LEAN_OPS
LEAN_TEMPLATE = """-- Generated by scripts/formal/sumeragi_build_state_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledOwnProposalProgram
import Sumeragi.CompiledLearnProgram

/-! # Compiled build state machine and block store

The normal-return projection of the reviewed MIR of the writers of `Core.view`,
`Core.build`, `Core.fresh_build` and `Core.high_tc` (`machine/propose.rs`,
`machine/round.rs`, `machine/timeout.rs`, `machine/restart.rs`) onto the state `St`,
and of the writers of `Core.blocks` (`put_body`, `on_body`, `prune_bodies`,
`flush_pending_apply`) onto `Store`. `fresh` is `fresh_build.is_some()`; a TC is its
`CompiledJustifyProgram.TcHead`; bodies are identities and `AvailableBody::hash(&body,
crypto)` is the function `hash` (`Core.crypto` is written only by `Core::blank`).

The decisions of `propose`, `try_repropose`, `request_authoring` and
`on_payload_authored` are `CompiledOwnProposalProgram`'s; `on_verified_tc` writes
nothing when `tc.view.checked_add(1)` is `None` and its replacement test is
`CompiledLearnProgram.newerTc`. Results of other calls
(`leader_eligible()`, `Core.now`, `Core.next_req`, the deadlines, the payload and
template checks, `record_matches_tip`, `SafetyRecord::resume_view`) are observations.

Read from the MIR: `aim_proposal`'s guard `tip.height.checked_add(⟪aimOffset⟫) ⟪aimHeight⟫ Some(height)`;
`build_tick`'s tests `now ⟪tickScheduled⟫ at` (Scheduled), `deadline ⟪tickDeadline⟫ MAX`
and `now ⟪tickRequested⟫ deadline` (Requested), `now ⟪tickIdle⟫ until` (IdleWait) and its
`too_large` constant `⟪tickTooLarge⟫`; `request_build`'s `ready` constant `⟪requestReady⟫`;
`on_payload_built`'s request test `⟪builtReq⟫` and its no-payload `too_large` constant `⟪builtNone⟫`;
`on_control_witness_built`'s request test `⟪witnessReq⟫`; `on_payload_ready`'s tests `⟪readyRequested⟫` and
`⟪readyIdle⟫` and its `ready` constant `⟪readyFlag⟫`; `advance_to`'s guard `w ⟪advanceOp⟫ view`;
`enter_height`'s view `⟪enterView⟫`; and `restore_round`'s view test `resume ⟪restoreView⟫ view`. -/
namespace Sumeragi.CompiledBuildStateProgram

open CompiledJustifyProgram (TcHead Exclusion permitsFresh)
open CompiledOwnProposalProgram

/-- `u64::MAX`. -/
def u64Max : UInt64 := 18446744073709551615

/-- `Core.build`; the constructor order is `build_tick`'s discriminant order. -/
inductive Build where
  | idle
  | scheduled (due : UInt64)
  | requested (req deadline : UInt64) (ready : Bool)
  | idleWait (req wake : UInt64)
  deriving DecidableEq, Repr

/-- The projected state: `Core.view`, `Core.build`, `fresh_build.is_some()`, `Core.high_tc`. -/
structure St where
  view : UInt64
  build : Build
  fresh : Bool
  highTc : Option TcHead
  deriving DecidableEq, Repr

/-- `Core::blank`'s values. -/
def blankSt : St := ⟨0, .idle, false, none⟩

/-- `reset_view` (bb0–bb1): `build = Build::Idle; fresh_build = None`. -/
def resetView (s : St) : St := { s with build := .idle, fresh := false }

/-- Observations at an `aim_proposal` hint from the driver. -/
structure AimIn where
  halted : Bool
  tipHeight : UInt64
  height : UInt64
  awaiting : Bool
  /-- The result of `propose_time` after `Pacemaker::aim`. -/
  due : UInt64

/-- The hint can retime a scheduled build of the next height. The pacemaker's timing
history itself is outside the build-state projection. -/
def aimProposal (i : AimIn) (s : St) : St :=
  match s.build with
  | .scheduled _ =>
    if i.halted || checkedAdd i.tipHeight ⟪aimOffset⟫ ⟪aimHeight⟫ some i.height || i.awaiting then s
    else { s with build := .scheduled i.due }
  | _ => s

/-- Observations of one `request_build()` call. -/
structure RequestIn where
  /-- `leader_eligible()`. -/
  eligible : Option Me
  /-- `Core.next_req`. -/
  req : UInt64
  /-- `now.saturating_add(local.payload_deadline)`. -/
  deadline : UInt64

/-- `request_build`: `Build::Idle` when not eligible; otherwise a fresh `FreshBuild` and
`Build::Requested { req, deadline, ready: ⟪requestReady⟫ }`. -/
def requestBuild (r : RequestIn) (s : St) : St :=
  match r.eligible with
  | none => { s with build := .idle }
  | some _ => { s with fresh := true, build := .requested r.req r.deadline ⟪requestReady⟫ }

/-- Observations at one unanswered fetch. The alternate may change after the request. -/
structure RetryIn where
  repropose : Bool
  now : UInt64
  entered : UInt64
  fetchRetry : UInt64
  hash : Nat
  alternate : Option Exclusion
  request : RequestIn

/-- The elapsed-time test uses saturating addition. Equality with a valid UInt64 view
also rules out checked addition overflowing the TC view. -/
def retryAllowed (i : RetryIn) (s : St) : Bool :=
  i.repropose && decide (s.build = .idle) &&
    decide (i.now.toNat ⟪retryDue⟫ min (i.entered.toNat + i.fetchRetry.toNat) u64Max.toNat) &&
    s.highTc.any (fun tc =>
      (tc.view.toNat + 1 ⟪retryView⟫ s.view.toNat) &&
      tc.high.any (fun q => q.fields.value.blockHash ⟪retryHashEq⟫ i.hash) &&
      i.alternate.any (permitsFresh tc))

/-- `retry_excluded_high` only requests work. It does not reserve a proposal. -/
def retryExcludedHigh (i : RetryIn) (s : St) : St :=
  if retryAllowed i s then requestBuild i.request s else s

/-- `wait_for_work(req, ready, too_large)`: `fresh_build = None`, then `request_build()` when
`ready && !too_large`, otherwise `Build::IdleWait { req, until: wake }`. -/
def waitForWork (req : UInt64) (ready tooLarge : Bool) (r : RequestIn) (wake : UInt64) (s : St) : St :=
  let s := { s with fresh := false }
  if ready then (if tooLarge then { s with build := .idleWait req wake } else requestBuild r s)
  else { s with build := .idleWait req wake }

/-- Observations of one `build_tick()` call. -/
structure TickIn where
  now : UInt64
  request : RequestIn
  /-- `wait_for_work`'s `until`: `now.saturating_add(cfg.params.payload_retry_interval)`. -/
  wake : UInt64

/-- `build_tick`: a due `Scheduled` or `IdleWait` requests a build; a due finite
`Requested` deadline waits for work. -/
def buildTick (i : TickIn) (s : St) : St :=
  match s.build with
  | .scheduled due => if decide (i.now ⟪tickScheduled⟫ due) then requestBuild i.request s else s
  | .requested req deadline ready =>
    if (deadline ⟪tickDeadline⟫ u64Max) && decide (i.now ⟪tickRequested⟫ deadline) then
      waitForWork req ready ⟪tickTooLarge⟫ i.request i.wake s
    else s
  | .idleWait _ wake => if decide (i.now ⟪tickIdle⟫ wake) then requestBuild i.request s else s
  | .idle => s

/-- Observations of one `on_payload_built(req, payload)` call. -/
structure BuiltIn where
  awaiting : Bool
  req : UInt64
  /-- `fresh_build.payload.is_some()`. -/
  payload : Bool
  /-- `fresh_build.authoring.is_some()`. -/
  authoring : Bool
  /-- The `BuiltPayload` argument is `Some`. -/
  built : Bool
  /-- Closure 0: the payload length exceeds `max_bytes`. -/
  tooLarge : Bool
  /-- `payload.admitted_to(&body_budget)`. -/
  admitted : Bool
  request : RequestIn
  /-- `wait_for_work`'s `until`. -/
  wake : UInt64

/-- `on_payload_built`: for the requested build, wait for work without a payload or with a
payload that is too large; store an admitted payload and set `deadline = MAX`. -/
def onPayloadBuilt (i : BuiltIn) (s : St) : St :=
  if i.awaiting then s else
  match s.build with
  | .requested r _ ready =>
    if !s.fresh then s else
    if i.req ⟪builtReq⟫ r then s else
    if i.payload || i.authoring then s else
    if !i.built then waitForWork i.req ready ⟪builtNone⟫ i.request i.wake s else
    if !i.admitted then s else
    if i.tooLarge then waitForWork i.req ready i.tooLarge i.request i.wake s else
    { s with build := .requested i.req u64Max ready }
  | _ => s

/-- Observations of one `on_control_witness_built(req, context, witness)` call. -/
structure WitnessIn where
  awaiting : Bool
  req : UInt64
  /-- `fresh_build.payload.is_none()`. -/
  noPayload : Bool
  /-- `context != fresh_build.context`. -/
  otherContext : Bool

/-- Whether `on_control_witness_built` calls `request_authoring` (bb0–bb13): not awaiting,
`Build::Requested { req: r, .. }` with `req == r`, `fresh_build` holding a payload for the
same context. -/
def witnessCalls (i : WitnessIn) (s : St) : Bool :=
  if i.awaiting then false else
  match s.build with
  | .requested r _ _ => s.fresh && !(i.req ⟪witnessReq⟫ r) && !i.noPayload && !i.otherContext
  | _ => false

/-- `request_authoring`'s writes: `Build::Idle` when not eligible; otherwise only
`fresh_build.authoring` (the template and its justification, `requestAuthoring`). -/
def authoringEffect (a : AuthoringIn) (s : St) : St :=
  match a.eligible with
  | none => { s with build := .idle }
  | some _ => s

/-- `on_control_witness_built` → `request_authoring`. -/
def onControlWitnessBuilt (i : WitnessIn) (a : AuthoringIn) (s : St) : St :=
  if witnessCalls i s then authoringEffect a s else s

/-- Observations of one `on_payload_ready(req)` call. -/
structure ReadyIn where
  awaiting : Bool
  req : UInt64
  request : RequestIn

/-- `on_payload_ready`: mark the requested build ready, or request a build from `IdleWait`. -/
def onPayloadReady (i : ReadyIn) (s : St) : St :=
  if i.awaiting then s else
  match s.build with
  | .requested r deadline _ =>
    if r ⟪readyRequested⟫ i.req then { s with build := .requested r deadline ⟪readyFlag⟫ } else s
  | .idleWait r _ => if r ⟪readyIdle⟫ i.req then requestBuild i.request s else s
  | _ => s

/-- `propose_block`'s writes (bb2–bb4) for `leader_eligible()`: `build = Build::Idle;
fresh_build = None`. -/
def blockEffect (eligible : Option Me) (s : St) : St :=
  match eligible with
  | none => s
  | some _ => { s with build := .idle, fresh := false }

/-- `propose`: `Build::Scheduled(due)` (view zero), `request_build()`, `propose_block`, or no
projected write. -/
def proposeEffect (i : ProposeIn) (due : UInt64) (r : RequestIn) (b : Option Me) (s : St) : St :=
  match propose i with
  | .schedule => { s with build := .scheduled due }
  | .build => requestBuild r s
  | .block _ _ => blockEffect b s
  | .fetch _ => s
  | .idle => s

/-- `try_repropose` → `propose_block`. -/
def reproposeEffect (i : ReproposeIn) (b : Option Me) (s : St) : St :=
  match tryRepropose i with
  | some _ => blockEffect b s
  | none => s

/-- An exact but deferred authoring returns to the bounded build wait before
reservation. A different request or a late completion leaves the build alone. -/
def authoredEffect (i : AuthoredIn) (b : Option Me) (s : St) : St :=
  match s.build with
  | .requested req _ _ =>
    if !s.fresh then s else
    match authoredCandidate { i with requested := some req.toNat } with
    | none => s
    | some _ =>
      if i.deferReservation then { s with build := .idleWait req i.retryWake, fresh := false }
      else if (authoredAttachments { i with requested := some req.toNat }).isSome then blockEffect b s
      else s
  | _ => s

/-- `commit_height` (bb34–bb35): `build = Build::Idle; fresh_build = None`. -/
def commitClear (s : St) : St := { s with build := .idle, fresh := false }

/-- `advance_to(w, _)` (bb0–bb2): `view = w; reset_view()` unless `w ⟪advanceOp⟫ view` or awaiting. -/
def advanceTo (w : UInt64) (awaiting : Bool) (s : St) : St :=
  if decide (w ⟪advanceOp⟫ s.view) then s else if awaiting then s else resetView { s with view := w }

/-- `enter_height` (bb22, bb39–bb41): `view = ⟪enterView⟫; reset_view()`, then `high_tc = None`. -/
def enterHeight (s : St) : St := { resetView { s with view := ⟪enterView⟫ } with highTc := none }

/-- Observations of one `restore_round(record)` call. -/
structure RestoreIn where
  /-- `record_matches_tip(&record)`; otherwise `halt`. -/
  tipMatches : Bool
  /-- `signer()`. -/
  signer : Option Me
  /-- `record.high_tc`. -/
  highTc : Option TcHead
  /-- `record.resume_view()`. -/
  resume : UInt64

/-- `restore_round` up to its view write (bb0–bb23): `high_tc.clone_from(&record.high_tc)`,
then `view = resume` when `resume ⟪restoreView⟫ view`. It does not call `reset_view`. -/
def restoreRound (r : RestoreIn) (s : St) : St :=
  if !r.tipMatches then s else
  match r.signer with
  | none => s
  | some _ =>
    let s := { s with highTc := r.highTc }
    if decide (r.resume ⟪restoreView⟫ s.view) then { s with view := r.resume } else s

/-- `on_verified_tc(tc, _)`: no write when `tc.view.checked_add(1)` is `None` (bb0–bb1, bb3);
otherwise `high_tc = Some(tc)` when `newerTc` (bb2, bb4–bb7). -/
def storeTc (tc : TcHead) (s : St) : St :=
  if tc.view.toNat + 1 < 2 ^ 64 then
    if CompiledLearnProgram.newerTc (s.highTc.map (·.view)) tc.view then { s with highTc := some tc } else s
  else s

/-! ## The block store -/

/-- `Core.blocks`: block hash to body. -/
abbrev Store := Nat → Option Nat

/-- `Core::blank`: `BTreeMap::new()`. -/
def emptyStore : Store := fun _ => none

/-- `put_body(bh, block)`: `blocks.insert(bh, block)` unless `blocks.contains_key(&bh)`. -/
def putBody (k b : Nat) (st : Store) : Store :=
  match st k with
  | some _ => st
  | none => fun x => if x = k then some b else st x

/-- Observations of one `wanted_body_hash(&block)` call. -/
structure WantedIn where
  /-- `wants.get(&bh)` is `Some`. -/
  wanted : Bool
  otherHeight : Bool
  admitted : Bool
  otherInstance : Bool
  /-- `config(want.height).is_none_or(|config| block.source().config() != config)`. -/
  configRejects : Bool

/-- `wanted_body_hash(&block)`: `Some(AvailableBody::hash(&block, crypto))` for a wanted
admissible body. -/
def wantedBodyHash (i : WantedIn) (hash : Nat → Nat) (b : Nat) : Option Nat :=
  if !i.wanted then none else
  if i.otherHeight || !i.admitted || i.otherInstance || i.configRejects then none else some (hash b)

/-- `on_body(block)`: `put_body(bh, block)` for `Some(bh) = wanted_body_hash(&block)`. -/
def onBody (i : WantedIn) (hash : Nat → Nat) (b : Nat) (st : Store) : Store :=
  match wantedBodyHash i hash b with
  | none => st
  | some bh => putBody bh b st

/-- `prune_bodies`: `blocks.retain(|bh, _| keep.contains(bh))`. -/
def retainBodies (keep : Nat → Bool) (st : Store) : Store := fun x => if keep x then st x else none

/-- `flush_pending_apply`: `blocks.remove(&bh)`. -/
def removeBody (k : Nat) (st : Store) : Store := fun x => if x = k then none else st x

/-! ## Inventories checked against the whole reducer -/

/-- Every assignment, drop or mutable loan of `Core.view`, `Core.build`, `Core.fresh_build`,
`Core.high_tc`, `Core.blocks` and `Core.crypto`. -/
def writers : List String := ⟪writers⟫

/-- Each modeled function and its model here. -/
def models : List (String × String) := ⟪models⟫

/-- For each modeled function, the modeled functions it reaches through unmodeled callees. -/
def modelCalls : List (String × List String) := ⟪modelCalls⟫

/-- Modeled functions inlined into their callers' models, with every call site. -/
def inlined : List (String × List String) := ⟪inlined⟫

end Sumeragi.CompiledBuildStateProgram
"""


def render(ops, actual, advance):
    o = {}
    for name, value in ops.items():
        o[name] = value if name in ("aimOffset", "requestReady", "tickTooLarge", "builtNone", "readyFlag", "enterView") \
            else LEAN_OPS[value]
    o["advanceOp"] = LEAN_OPS[advance]
    o["writers"] = own._lean_strings(actual["writers"].splitlines())
    o["modelCalls"] = "[\n  " + ",\n  ".join(
        f'("{row.split(" | ")[0]}", [{", ".join(chr(34) + g + chr(34) for g in row.split(" | ")[1].split())}])'
        for row in actual["calls"].splitlines()) + "]"
    o["models"] = "[\n  " + ",\n  ".join(f'("{f}", "{MODELS[f]}")' for f in sorted(MODELS)) + "]"
    o["inlined"] = "[\n  " + ",\n  ".join(
        f'("{t}", [{", ".join(chr(34) + c + chr(34) for c in INLINED[t])}])' for t in sorted(INLINED)) + "]"
    text = LEAN_TEMPLATE
    for key, value in o.items():
        text = text.replace("⟪" + key + "⟫", value)
    require("⟪" not in text, "unfilled Lean template field")
    return text


def generate(mir):
    advance = reused(mir)
    actual, ops = extracted(mir)
    common.check_templates(actual, EXPECTED, "build state")
    return render(ops, actual, advance)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled build state machine matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
