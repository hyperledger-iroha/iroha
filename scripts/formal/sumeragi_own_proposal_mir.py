#!/usr/bin/env python3
"""Compile the leader's own-proposal path from the pinned rustc MIR.

A leader votes Prepare for its own proposal without `on_proposal`: `propose`,
`try_repropose` and `on_payload_authored` call `propose_block(block, justify)`,
which calls `send_proposal(me, block, justify)`; `resend_recorded_proposal`
calls `send_proposal` with the recorded justification. `send_proposal` ends
with `accept_proposal(None, proposal, bh, ad)` when no proposal is held. This
translator checks the complete normal blocks of

* `leader_eligible` and its three closures;
* `propose` and its two closures (the TC filter `tc.view + 1 == view` and the
  `MS10a` lock filter), `try_repropose` and its closure, `request_authoring`
  (the justification stored with the fresh header template),
  `on_payload_authored` and its closure;
* `propose_block` and its closure, `send_proposal` and its eight closures,
  `resend_recorded_proposal` and its two closures,

against reviewed templates. The comparisons and constants that decide which
TC and which block reach `send_proposal` are read from the MIR and emitted
into `CompiledOwnProposalProgram.lean`; every other instruction must match or
the translator fails with `Unsupported`. `accept_proposal` itself is checked
by `sumeragi_justify_mir.py` (`CompiledJustifyProgram.accept`).

It also checks, over the whole reducer and failing closed on any change:

* the writer table of `Core.high_tc`: every statement that assigns, drops or
  mutably borrows it (`on_verified_tc`, `restore_round`, `enter_height`), the
  `Core` aggregate that constructs it (`Core::blank`), the absence of
  whole-`Core` assignments, and the callers of `on_verified_tc` with their
  constant `justify` argument (`on_tc`, `try_form_tc`, `check_justify`);
* the call sites of `send_proposal`, `propose_block`, `accept_proposal`,
  `request_authoring`, `request_build`, `resend_recorded_proposal`,
  `try_repropose` and `propose`;
* the writers of `Core.fresh_build`, `FreshBuild.authoring`, `Core.build`
  and `SafetyRecord.proposal` (the stored justification and the recorded
  proposal the resend path re-sends);
* the frame between a decision and the `accept_proposal` call: no `Core`
  method reachable from `propose_block` (other than `send_proposal`) or from
  `send_proposal` (other than `accept_proposal`), following closures, writes
  or mutably borrows `Core.view` or `Core.high_tc`, receives a `Core`
  reference through anything but a `Core` method, or calls a trait object
  outside the reviewed list.

Debug-scope and storage markers are skipped; cleanup blocks and unwind edges
are not interpreted: the results concern normal returns.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_cert_cache_mir as common  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported, require  # noqa: E402,F401
import sumeragi_learn_mir as learn  # noqa: E402
import sumeragi_signing_mir as signing  # noqa: E402
import sumeragi_signing_trace_mir as trace  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledOwnProposalProgram.lean"
MACHINE = common.MACHINE
PROPOSE = MACHINE + "propose.rs"
STRUCTS = common.STRUCTS + ("RecordedProposal", "FreshBuild", "Me")

PROGRAMS = {
    "eligible": "leader_eligible",
    "eligibleRecord": "leader_eligible::{closure#0}",
    "eligibleRecorded": "leader_eligible::{closure#1}",
    "eligibleTimeout": "leader_eligible::{closure#2}",
    "propose": "propose",
    "proposeNext": "propose::{closure#0}",
    "proposeLock": "propose::{closure#1}",
    "repropose": "try_repropose",
    "reproposeBody": "try_repropose::{closure#0}",
    "authoring": "request_authoring",
    "authored": "on_payload_authored",
    "authoredAdmission": "on_payload_authored::{closure#0}",
    "authoredHigh": "on_payload_authored::{closure#1}",
    "authoredWitness": "on_payload_authored::{closure#2}",
    "block": "propose_block",
    "blockRecord": "propose_block::{closure#0}",
    "send": "send_proposal",
    "sendParent": "send_proposal::{closure#0}",
    "sendRetained": "send_proposal::{closure#1}",
    "sendRetainedMatch": "send_proposal::{closure#1}::{closure#0}",
    "sendSignature": "send_proposal::{closure#2}",
    "sendHigh": "send_proposal::{closure#3}",
    "sendCertified": "send_proposal::{closure#4}",
    "sendAdmission": "send_proposal::{closure#5}",
    "sendSigner": "send_proposal::{closure#6}",
    "sendSign": "send_proposal::{closure#7}",
    "sendOutcome": "send_proposal::{closure#8}",
    "resend": "resend_recorded_proposal",
    "resendRecord": "resend_recorded_proposal::{closure#0}",
    "resendMatch": "resend_recorded_proposal::{closure#1}",
}

EQ = ("Eq", "Ne")
ORDER = ("Gt", "Ge", "Lt", "Le")
OPERATORS = {
    # (program, pattern with one group, name, allowed values or None for a decimal literal)
    "leaderOp": ("eligible", r"_14 = (Eq|Ne)\(move _15, move _17\)", EQ),
    "recordedBlocks": ("eligible", r"bb15: _13 = const (false|true);", ("false", "true")),
    "recordedOp": ("eligibleRecorded", r"_0 = (Ge|Gt|Le|Lt)\(move _3, move _4\)", ORDER),
    "timeoutOp": ("eligibleTimeout", r"_0 = (Lt|Le|Gt|Ge)\(copy _2, move _3\)", ORDER),
    "proposeZero": ("propose", r"_6 = (Eq|Ne)\(move _7, const 0_u64\)", EQ),
    "proposeOffset": ("proposeNext", r"checked_add\(move _5, const (\d+)_u64\)", None),
    "proposeEq": ("proposeNext", r"_0 = <@Option<u64> as PartialEq>::(eq|ne)\(move _3, move _6\)", ("eq", "ne")),
    "ignoreLock": ("proposeLock", r"_0 = Not\(const (false|true)\)", ("false", "true")),
    "reproposeOffset": ("repropose", r"checked_add\(move _17, const (\d+)_u64\)", None),
    "reproposeEq": ("repropose", r"_14 = <@Option<u64> as PartialEq>::(eq|ne)\(move _15, move _18\)", ("eq", "ne")),
    "authoringZero": ("authoring", r"_11 = (Eq|Ne)\(move _12, const 0_u64\)", EQ),
    "authoringOffset": ("authoring", r"checked_add\(move _21, const (\d+)_u64\)", None),
    "authoringEq": ("authoring", r"_18 = <@Option<u64> as PartialEq>::(eq|ne)\(move _19, move _22\)", ("eq", "ne")),
    "reqOp": ("authored", r"_27 = (Ne|Eq)\(copy _2, copy _25\)", EQ),
    "templateHeight": ("authored", r"_45 = (Ne|Eq)\(move _46, move _47\)", EQ),
    "originView": ("authored", r"_48 = (Ne|Eq)\(move _49, move _50\)", EQ),
    "heldOp": ("send", r"_144 = @Option::<(?:machine::)?Held>::(is_none|is_some)\(move _145\)", ("is_none", "is_some")),
    "resendView": ("resendMatch", r"_3 = (Eq|Ne)\(move _4, move _5\)", EQ),
    "resendHash": ("resendMatch", r"_0 = <Hash32 as PartialEq>::(eq|ne)\(move _6, copy _8\)", ("eq", "ne")),
}


def check_proposal_clone(mir):
    """Bind both outgoing copies to the complete locally signed proposal."""
    reader.check_signature_clones(mir)
    item = reader.method(mir, "crates/iroha_sumeragi/src/message.rs", "clone",
                         "(_1: &message::Proposal) -> message::Proposal")
    rows = {key: " ".join(block) for key, block in reader.blocks(item).items()}
    require(rows == {
        "bb0": "_3 = &((*_1).0: types::Hash32); _2 = <Hash32 as Clone>::clone(copy _3) -> [return: bb1, unwind continue];",
        "bb1": "_5 = &((*_1).1: u64); _4 = copy (*_5); _7 = &((*_1).2: u64); _6 = copy (*_7); "
               "_9 = &((*_1).3: message::BlockHeader); _8 = <BlockHeader as Clone>::clone(copy _9) -> [return: bb2, unwind continue];",
        "bb2": "_11 = &((*_1).4: std::option::Option<message::TimeoutCert>); "
               "_10 = <std::option::Option<TimeoutCert> as Clone>::clone(copy _11) -> [return: bb3, unwind: bb10];",
        "bb3": "_13 = &((*_1).5: std::option::Option<std::boxed::Box<message::TimeoutCert>>); "
               "_12 = <std::option::Option<Box<TimeoutCert>> as Clone>::clone(copy _13) -> [return: bb4, unwind: bb9];",
        "bb4": "_15 = &((*_1).6: std::option::Option<message::Qc>); "
               "_14 = <std::option::Option<Qc> as Clone>::clone(copy _15) -> [return: bb5, unwind: bb8];",
        "bb5": "_17 = &((*_1).7: types::signatures::IndividualWire); "
               "_16 = <IndividualWire as Clone>::clone(copy _17) -> [return: bb6, unwind: bb7];",
        "bb6": "_0 = message::Proposal { instance: move _2, height: move _4, view: move _6, header: move _8, "
               "justify: move _10, exclusion: move _12, parent_qc: move _14, sig: move _16 }; return;",
    }, "unreviewed proposal clone")


def programs(mir):
    check_proposal_clone(mir)
    return {alias: common.program(mir, PROPOSE, name, None, STRUCTS) for alias, name in PROGRAMS.items()}


def extract(text, pattern, what, choices):
    hits = list(re.finditer(pattern, text))
    require(len(hits) == 1, f"own-proposal site {what}")
    value = hits[0][1]
    require(choices is None and value.isdigit() or choices is not None and value in choices,
            f"own-proposal value {what} = {value}")
    return text[:hits[0].start(1)] + "@" + what + text[hits[0].end(1):], value


# ---------------------------------------------------------------------------
# Inventories over the whole reducer

WHOLE = ("Core", "SafetyRecord", "FreshBuild")

def _short(full):
    return re.sub(r"^[\w:]*<impl at ([\w/.]+):\d+:\d+: \d+:\d+>::",
                  lambda m: m[1].rsplit("/", 1)[-1] + "::", full)


def high_tc_writers(mir):
    """Every write of `Core.high_tc`: statements, aggregates, whole-`Core` stores, entries."""
    out = [row for row in learn.writers(mir) if "Core.high_tc" in row]
    for full, ps, ret, body in common.functions(mir):
        types, normal, _ = common.parse(ps, body, full)
        for line in body.splitlines():
            row = line.strip()
            if re.search(r"= Core \{", row):
                field = re.search(r"\bhigh_tc: (move|copy|const) ([^,}]+)", row)
                require(field, f"Core aggregate without high_tc in {_short(full)}")
                out.append(f"{_short(full)} | Core {{ high_tc: {field[1]} {re.sub(r'_[0-9]+', '_', field[2])} }}")
            if row.startswith("("):
                place, _ = learn.access(row, 0)
                typ = _place_type(place, types) or place
                # A field of type Option<SafetyRecord> or Option<FreshBuild> is a `state_writers`
                # row. Behind a pointer such an option is a store that no field names.
                whole = _struct(typ) in WHOLE
                if place.startswith("(*"):
                    whole = re.search(rf"\b(?:{'|'.join(WHOLE)})\b", typ)
                require(not whole, f"whole store of {typ} in {_short(full)}")
    out.extend(f"entry | {row}" for row in learn.call_sites(mir) if " | on_verified_tc | " in row)
    return out


CALLEES = ("send_proposal", "propose_block", "accept_proposal", "request_authoring", "request_build",
           "resend_recorded_proposal", "try_repropose", "propose")


def call_sites(mir):
    """Every call of the path's functions, with the caller and the argument shape."""
    out = []
    pattern = re.compile(r"::(" + "|".join(CALLEES) + r")\((.*?)\) -> ")
    for full, ps, ret, body in common.functions(mir):
        _, normal, _ = common.parse(ps, body, full)
        for rows in normal.values():
            for row in rows:
                for m in pattern.finditer(row):
                    args = re.sub(r"_\d+", "_", m[2])
                    out.append(f"{_short(full)} | {m[1]}({args})")
    return sorted(out)


def _place_type(place, types):
    """Declared type of a MIR place, or None for an enum payload or an unknown element."""
    if re.fullmatch(r"_\d+", place):
        require(place in types, f"undeclared local {place}")
        return types[place]
    if place.startswith("(*") and common._balanced(place, 0) == len(place):
        inner = _place_type(place[2:-1], types)
        return inner and re.sub(r"^(?:&(?:mut )?|\*(?:mut|const) )", "", inner)
    if place.endswith("]"):
        array = re.fullmatch(r"\[(.+?)(?:; [^;]+)?\]", _place_type(place[:place.rindex("[")], types) or "")
        return array and array[1]
    if m := re.fullmatch(r"\((.+)\.\d+: (.+)\)", place):
        return m[2]
    require(re.fullmatch(r"\(.+ as (?:variant#)?\w+\)", place), f"unknown place {place}")
    return None


def _struct(typ):
    """`&mut machine::Core` -> `Core`; references, boxes and generic arguments are dropped."""
    typ = signing._writer_type(typ)
    while typ != (inner := re.sub(r"^(?:&(?:mut )?|\*(?:mut|const) |(?:std::boxed::)?Box<(?=.*>$))", "", typ)):
        typ = inner
    return re.sub(r"[<>].*$", "", typ).rsplit("::", 1)[-1]


def _field_writers(mir, typ, aggregate, fields):
    """Every statement that assigns, drops or mutably borrows the named fields of `typ`.

    A write must name the field itself, through one local or one reference to its owner.
    A write inside the field, through a longer path to the owner, or to an element of
    unknown type is unsupported."""
    layout = common.layout(mir, aggregate)
    require(layout is not None and set(fields) <= layout.keys(), f"{aggregate} layout")
    index = {str(layout[f]): f for f in fields}
    head = re.compile(r"\.(" + "|".join(index) + r"): ")
    out = []
    for full, ps, ret, body in common.functions(mir):
        types, _, _ = common.parse(ps, body, full)
        types.setdefault("_0", ret)
        for line in body.splitlines():
            row = line.strip()
            if row.startswith(("let ", "debug ", "scope ")):
                continue
            for m in head.finditer(row):
                start = _enclosing(row, m.start())
                base = row[start + 1:m.start()]
                owner = _place_type(base, types)
                if _struct(owner or "") != typ and (owner is not None or not base.endswith("]")):
                    continue
                place, use = learn.access(row, start)
                if use == "read":
                    continue
                require(owner is not None and place == row[start:common._balanced(row, start)]
                        and re.fullmatch(r"_\d+|\(\*_\d+\)", base),
                        f"write through a nested projection in {_short(full)}: {row}")
                shown = row.replace(place, f"{typ}.{index[m[1]]}")
                shown = re.sub(r"_\d+", "_", shown)
                shown = re.sub(r" -> \[return: bb\d+, unwind(?: continue|: bb\d+)\];", ";", shown)
                out.append(f"{_short(full)} | {shown}")
    return out


def _enclosing(text, end):
    """Index of the innermost parenthesis open at text[end]."""
    depth = 0
    for i in range(end - 1, -1, -1):
        depth += {")": 1, "(": -1}.get(text[i], 0)
        if depth < 0:
            return i
    raise Unsupported(f"own-proposal MIR: projection without a base in {text}")


def state_writers(mir):
    rows = (_field_writers(mir, "Core", "Core", ("fresh_build", "build", "safety"))
            + _field_writers(mir, "FreshBuild", "FreshBuild", ("authoring",))
            + _field_writers(mir, "SafetyRecord", "SafetyRecord", ("proposal",)))
    return rows


# ---------------------------------------------------------------------------
# Frame between the decision and `accept_proposal`

FRAME_SKIP = {"propose_block": {"send_proposal"}, "send_proposal": {"accept_proposal"}}
FRAME_FIELDS = {"view", "high_tc"}
FRAME_DYNAMIC = {("sign", "<dyn Signer as Signer>::sign"),
                 ("send_proposal::{closure#7}", "<dyn Signer as Signer>::sign_proposal")}
FRAME_FORBIDDEN = ("on_verified_tc", "advance_to", "enter_height", "restore_round", "reset_view")


def frame(mir):
    """The `Core` methods reached between a decision and `accept_proposal`; none writes the frame."""
    funcs = [f for f in trace._functions(mir) if MACHINE in f[0] and "<impl at" in f[0]]
    core, closures, info = {}, {}, {}
    for name, params, ret, body in funcs:
        tail = trace._short(name)
        if "::{closure#" not in tail and re.match(r"_1: &(?:mut )?Core(?:,|$)", params):
            require(tail not in core, f"duplicate Core method {tail}")
            core[tail] = name
    for name, params, ret, body in funcs:
        tail = trace._short(name)
        if "::{closure#" in tail:
            if core.get(tail.split("::{closure#", 1)[0]) != name.split("::{closure#", 1)[0]:
                continue
            cid = re.match(r"_1: (?:&(?:mut )?)?(\{closure@[^}]+\})", params)
            require(cid and cid[1] not in closures, f"closure identity {tail}")
            closures[cid[1]] = tail
        elif core.get(tail) != name:
            continue
        locals_ = {"_0": signing._writer_type(ret)}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", params):
            locals_[m[1]] = signing._writer_type(m[2])
        info[tail] = (locals_, body)
    layout = signing.fields(mir, "Core")
    require(FRAME_FIELDS <= layout.keys(), "frame fields")
    layouts = {"Core": {i: f for f, i in layout.items() if f in FRAME_FIELDS}}

    def edges(f):
        require(f in info, f"unresolved frame function {f}")
        params_locals, body = info[f]
        declared, blocks = trace._graph(f, body)
        locals_ = {**params_locals, **declared}
        out, dynamic, touched = set(), set(), set()
        for cid, closure in closures.items():
            if cid in body and closure != f:
                out.add(closure)
        for clean, rows in blocks.values():
            for row in rows:
                if " = " in row:
                    dst, rhs = row.removesuffix(";").split(" = ", 1)
                    rhs = rhs.split(" -> ", 1)[0]
                    if not re.fullmatch(r"_\d+", dst):
                        _, written = signing._writer_place(dst, locals_, layouts)
                        touched |= {x for x in written if x != "Core.*"}
                    if borrow := re.fullmatch(r"&(?:raw )?mut (.+)", rhs):
                        _, loaned = signing._writer_place(borrow[1], locals_, layouts)
                        touched |= {x for x in loaned if x != "Core.*"}
                    require(not re.search(r"\bas \*mut\b|&raw mut \(\*_1\)", rhs), f"raw Core pointer in {f}")
                if clean:
                    continue
                call = trace._call(row)
                if call is None:
                    continue
                callee, args = call
                if m := trace.CORE_METHOD.fullmatch(callee):
                    require(m[1] in core, f"unresolved Core method {callee} in {f}")
                    if m[1] not in FRAME_SKIP.get(f, ()):
                        out.add(m[1])
                    continue
                if trace.DYNAMIC.fullmatch(callee):
                    dynamic.add((f, callee))
                for token in re.findall(r"_\d+", args):
                    require(not re.search(r"\bCore\b", locals_.get(token, "")),
                            f"Core reference passed to {callee} in {f}")
        return out, dynamic, touched

    roots = set()
    for f in FRAME_SKIP:
        out, dynamic, touched = edges(f)
        roots |= out
    reached, todo, dynamic_all = set(), sorted(roots), set()
    while todo:
        f = todo.pop()
        if f in reached:
            continue
        reached.add(f)
        out, dynamic, touched = edges(f)
        require(not touched, f"{f} writes the frame: {sorted(touched)}")
        dynamic_all |= dynamic
        todo.extend(sorted(out - reached))
    require(dynamic_all == FRAME_DYNAMIC, f"frame dynamic callees {sorted(dynamic_all ^ FRAME_DYNAMIC)}")
    for f in FRAME_FORBIDDEN:
        require(f in core and f not in reached, f"frame reaches {f}")
    return sorted(reached)


def extracted(mir):
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = extract(actual[owner], pattern, name, choices)
    actual["highTcWriters"] = "\n".join(high_tc_writers(mir))
    actual["calls"] = "\n".join(call_sites(mir))
    actual["stateWriters"] = "\n".join(state_writers(mir))
    actual["frame"] = "\n".join(frame(mir))
    return actual, ops


# Reviewed normal blocks and inventories. `@name` marks a value read from the MIR (OPERATORS).
OWN_EXPECTED = {
    'eligible': """@Option<Me>
bb0: _3 = Core::signer(copy _1) => bb1;
bb1: _2 = <@Option<Me> as Try>::branch(move _3) => bb2;
bb2: _4 = discriminant(_2); switchInt(move _4) -> [0: bb4, 1: bb5, otherwise: bb3];
bb3: unreachable;
bb4: _5 = copy ((_2 as Continue).0: machine::Me); _6 = copy Core.view; _10 = &Core.safety; _9 = @Option::<SafetyRecord>::as_ref(move _10) => bb6;
bb5: _0 = <@Option<Me> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb17;
bb6: _8 = @Option::<&SafetyRecord>::and_then::<&RecordedProposal, {closure leader_eligible::{closure#0}}>(move _9, const ZeroSized: {closure leader_eligible::{closure#0}}) => bb7;
bb7: _12 = &_6; _11 = {closure leader_eligible::{closure#1}} { view: move _12 }; _7 = @Option::<&RecordedProposal>::is_some_and::<{closure leader_eligible::{closure#1}}>(move _8, move _11) => bb8;
bb8: _16 = &Core.rnd; _15 = Round::leader(move _16) => bb9;
bb9: _17 = copy Me.index; _14 = @leaderOp(move _15, move _17); switchInt(move _14) -> [0: bb13, otherwise: bb10];
bb10: _19 = copy Core.timeout_view; _21 = &_6; _20 = {closure leader_eligible::{closure#2}} { view: move _21 }; _18 = @Option::<u64>::is_none_or::<{closure leader_eligible::{closure#2}}>(move _19, move _20) => bb11;
bb11: switchInt(move _18) -> [0: bb13, otherwise: bb12];
bb12: switchInt(copy _7) -> [0: bb14, otherwise: bb15];
bb13: _13 = const false; goto -> bb16;
bb14: _13 = const true; goto -> bb16;
bb15: _13 = const @recordedBlocks; goto -> bb16;
bb16: _0 = core::bool::<impl bool>::then_some::<Me>(move _13, copy _5) => bb17;
bb17: return;""",
    'eligibleRecord': """@Option<&RecordedProposal>
bb0: _3 = &SafetyRecord.proposal; _0 = @Option::<RecordedProposal>::as_ref(move _3) => bb1;
bb1: return;""",
    'eligibleRecorded': """bool
bb0: _3 = copy RecordedProposal.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = @recordedOp(move _3, move _4); return;""",
    'eligibleTimeout': """bool
bb0: _4 = no_retag copy (_1.0: &u64); _3 = copy (*_4); _0 = @timeoutOp(copy _2, move _3); return;""",
    'propose': """()
bb0: _40 = const false; _5 = &(*_1); _4 = propose::<impl Core>::leader_eligible(move _5) => bb1;
bb1: _3 = &_4; _2 = @Option::<Me>::is_none(move _3) => bb2;
bb2: switchInt(move _2) -> [0: bb3, otherwise: bb22];
bb3: _7 = copy Core.view; _6 = @proposeZero(move _7, const 0_u64); switchInt(move _6) -> [0: bb5, otherwise: bb4];
bb4: _9 = &Core.pm; _10 = copy Core.t_enter; _11 = copy ((Core.cfg.2: types::ChainParams).0: u64); _8 = Pacemaker::propose_time(move _9, move _10, move _11) => bb6;
bb5: _16 = &Core.high_tc; _15 = <@Option<TimeoutCert> as Clone>::clone(move _16) => bb7;
bb6: _12 = Build::Scheduled(copy _8); Core.build = move _12; goto -> bb22;
bb7: _18 = &Core.view; _17 = {closure propose::{closure#0}} { self: move _18 }; _14 = @Option::<TimeoutCert>::filter::<{closure propose::{closure#0}}>(move _15, move _17) => bb8;
bb8: _19 = discriminant(_14); switchInt(move _19) -> [1: bb9, 0: bb22, otherwise: bb12];
bb9: _40 = const true; _13 = move ((_14 as Some).0: message::TimeoutCert); _22 = &TimeoutCert.high_pqc; _21 = @Option::<Qc>::as_ref(move _22) => bb10;
bb10: _20 = @Option::<&Qc>::filter::<{closure propose::{closure#1}}>(move _21, const ZeroSized: {closure propose::{closure#1}}) => bb11;
bb11: _23 = discriminant(_20); switchInt(move _23) -> [0: bb13, 1: bb14, otherwise: bb12];
bb12: unreachable;
bb13: _0 = propose::<impl Core>::request_build(copy _1) => bb27;
bb14: _24 = copy ((_20 as Some).0: &message::Qc); _27 = &Core.blocks; _28 = &Qc.block_hash; _26 = BTreeMap::<Hash32, AvailableBody>::get::<Hash32>(move _27, copy _28) => bb15;
bb15: _25 = @Option::<&AvailableBody>::cloned(move _26) => bb16;
bb16: _29 = discriminant(_25); switchInt(move _29) -> [1: bb17, 0: bb18, otherwise: bb12];
bb17: _30 = move ((_25 as Some).0: availability::artifact::custody::AvailableBody); _40 = const false; _33 = move _13; _32 = @Option::<TimeoutCert>::Some(move _33); _34 = @Option::<Box<TimeoutCert>>::None; _31 = propose::<impl Core>::propose_block(copy _1, copy _30, move _32, move _34) => bb28;
bb18: Core.repropose = const true; _36 = &(*_1); _35 = Core::signer_keys(move _36, copy _24) => bb19;
bb19: _38 = copy Qc.block_hash; _39 = copy Core.height; _37 = machine::sync::<impl Core>::want(copy _1, move _38, move _39, copy _35) => bb29;
bb20: switchInt(copy _40) -> [0: bb21, otherwise: bb24];
bb21: _40 = const false; goto -> bb22;
bb22: return;
bb24: drop(_13) => bb21;
bb27: goto -> bb20;
bb28: goto -> bb20;
bb29: goto -> bb20;""",
    'proposeNext': """bool
bb0: _5 = copy TimeoutCert.view; _4 = core::num::<impl u64>::checked_add(move _5, const @proposeOffset_u64) => bb1;
bb1: _3 = &_4; _9 = no_retag copy (_1.0: &u64); _8 = copy (*_9); _7 = @Option::<u64>::Some(move _8); _6 = &_7; _0 = <@Option<u64> as PartialEq>::@proposeEq(move _3, move _6) => bb2;
bb2: return;""",
    'proposeLock': """bool
bb0: _0 = Not(const @ignoreLock); return;""",
    'repropose': """()
bb0: _27 = const false; _26 = const false; _4 = &Core.high_tc; _3 = <@Option<TimeoutCert> as Clone>::clone(move _4) => bb1;
bb1: _5 = discriminant(_3); switchInt(move _5) -> [1: bb2, 0: bb15, otherwise: bb23];
bb2: _27 = const true; _2 = move ((_3 as Some).0: message::TimeoutCert); _10 = &TimeoutCert.high_pqc; _9 = @Option::<Qc>::as_ref(move _10) => bb3;
bb3: _12 = &Core.blocks; _11 = {closure try_repropose::{closure#0}} { self: move _12 }; _8 = @Option::<&Qc>::and_then::<&AvailableBody, {closure try_repropose::{closure#0}}>(move _9, move _11) => bb4;
bb4: _7 = @Option::<&AvailableBody>::cloned(move _8) => bb5;
bb5: _13 = discriminant(_7); switchInt(move _13) -> [1: bb6, 0: bb7, otherwise: bb23];
bb6: _26 = const true; _6 = move ((_7 as Some).0: availability::artifact::custody::AvailableBody); _17 = copy TimeoutCert.view; _16 = core::num::<impl u64>::checked_add(move _17, const @reproposeOffset_u64) => bb8;
bb7: drop(_2) => bb14;
bb8: _15 = &_16; _20 = copy Core.view; _19 = @Option::<u64>::Some(move _20); _18 = &_19; _14 = <@Option<u64> as PartialEq>::@reproposeEq(move _15, move _18) => bb9;
bb9: switchInt(move _14) -> [0: bb11, otherwise: bb10];
bb10: _26 = const false; _22 = move _6; _27 = const false; _24 = move _2; _23 = @Option::<TimeoutCert>::Some(move _24); _25 = @Option::<Box<TimeoutCert>>::None; _21 = propose::<impl Core>::propose_block(copy _1, move _22, move _23, move _25) => bb24;
bb11: switchInt(copy _26) -> [0: bb12, otherwise: bb17];
bb12: _26 = const false; switchInt(copy _27) -> [0: bb13, otherwise: bb18];
bb13: _27 = const false; goto -> bb15;
bb14: _27 = const false; goto -> bb15;
bb15: return;
bb17: drop(_6) => bb12;
bb18: drop(_2) => bb13;
bb23: unreachable;
bb24: goto -> bb11;""",
    'reproposeBody': """@Option<&AvailableBody>
bb0: _4 = no_retag copy (_1.0: &std::collections::BTreeMap<types::Hash32, availability::artifact::custody::AvailableBody>); _3 = &Qc.block_hash; _0 = BTreeMap::<Hash32, AvailableBody>::get::<Hash32>(copy _4, copy _3) => bb1;
bb1: return;""",
    'authoring': """()
bb0: _68 = const false; _67 = const false; _66 = const false; _65 = const false; _64 = const false; _68 = const true; _8 = &(*_1); _7 = propose::<impl Core>::leader_eligible(move _8) => bb1;
bb1: _9 = discriminant(_7); switchInt(move _9) -> [1: bb2, 0: bb3, otherwise: bb42];
bb2: _6 = copy ((_7 as Some).0: machine::Me); _12 = copy Core.view; _11 = @authoringZero(move _12, const 0_u64); switchInt(move _11) -> [0: bb5, otherwise: bb4];
bb3: _5 = Build::Idle; Core.build = move _5; goto -> bb26;
bb4: _67 = const true; _10 = @Option::<TimeoutCert>::None; goto -> bb12;
bb5: _14 = &Core.high_tc; _13 = <@Option<TimeoutCert> as Clone>::clone(move _14) => bb6;
bb6: _64 = const true; _15 = discriminant(_13); switchInt(move _15) -> [1: bb8, 0: bb7, otherwise: bb42];
bb7: _69 = discriminant(_13); switchInt(move _69) -> [1: bb30, 0: bb25, otherwise: bb42];
bb8: _17 = &((_13 as Some).0: message::TimeoutCert); _21 = copy TimeoutCert.view; _20 = core::num::<impl u64>::checked_add(move _21, const @authoringOffset_u64) => bb9;
bb9: _19 = &_20; _24 = copy Core.view; _23 = @Option::<u64>::Some(move _24); _22 = &_23; _18 = <@Option<u64> as PartialEq>::@authoringEq(move _19, move _22) => bb10;
bb10: switchInt(move _18) -> [0: bb7, otherwise: bb11];
bb11: _64 = const false; _16 = move ((_13 as Some).0: message::TimeoutCert); _67 = const true; _10 = @Option::<TimeoutCert>::Some(copy _16); _64 = const false; goto -> bb12;
bb12: _26 = copy Core.instance; _62 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _70 = copy (_62.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _72 = copy _70 as *const () (PtrToPtr); _73 = copy _72 as usize (Transmute); _74 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _75 = BitAnd(copy _73, copy _74); _76 = Eq(copy _75, const 0_usize); assert(copy _76, "misaligned", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _73) success bb40;
bb13: _39 = &_3; _38 = ByteSequence::<SharedBytes<PayloadDomain>>::as_slice(move _39) => bb14;
bb14: _37 = PtrMetadata(copy _38); _36 = <u32 as TryFrom<usize>>::try_from(move _37) => bb15;
bb15: _35 = std::result::Result::<u32, TryFromIntError>::unwrap_or(move _36, const core::num::<impl u32>::MAX) => bb16;
bb16: _40 = copy Me.index; _42 = &Core.topo; _43 = &(Core.cfg.1: types::Committee); _44 = copy Core.view; _41 = Topology::skipped_leader_keys(move _42, copy _43, move _44) => bb17;
bb17: _45 = copy (*_4); _66 = const true; _25 = BlockHeader { instance: move _26, epoch: move _27, height: move _28, origin_view: move _29, parent_hash: move _30, parent_result: move _31, payload_hash: move _32, availability_digest: const types::Hash32::ZERO, payload_len: move _35, proposer: move _40, skipped_leaders: move _41, control_witness: move _45 }; _49 = &_25; _48 = <BlockHeader as Clone>::clone(move _49) => bb18;
bb18: _67 = const false; _50 = move _10; _47 = (move _48, move _50); _65 = const true; _46 = @Option::<(BlockHeader, @Option<TimeoutCert>)>::Some(move _47); _53 = &mut Core.fresh_build; _52 = @Option::<FreshBuild>::as_mut(move _53) => bb19;
bb19: _54 = const "original source retained"; _51 = @Option::<&mut FreshBuild>::expect(move _52, move _54) => bb20;
bb20: drop(FreshBuild.authoring) => bb21;
bb21: _65 = const false; FreshBuild.authoring = move _46; _65 = const false; _56 = &mut Core.out; _59 = &Core.cfg; _58 = <HeightConfig as Clone>::clone(move _59) => bb23;
bb23: _66 = const false; _60 = move _25; _68 = const false; _61 = move _3; _57 = Action::AuthorPayload { req: copy _2, config: move _58, header: move _60, payload: move _61 }; _55 = @Vec::<Action>::push(move _56, move _57) => bb24;
bb24: _66 = const false; _67 = const false; goto -> bb27;
bb25: _64 = const false; _67 = const false; goto -> bb26;
bb26: drop(_3) => bb27;
bb27: return;
bb30: switchInt(copy _64) -> [0: bb25, otherwise: bb31];
bb31: drop(((_13 as Some).0: message::TimeoutCert)) => bb25;
bb40: _77 = copy _70 as *const () (PtrToPtr); _78 = copy _77 as usize (Transmute); _79 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _80 = Eq(copy _78, const 0_usize); _81 = BitAnd(copy _80, copy _79); _82 = Not(copy _81); assert(copy _82, "null pointer dereference occurred") success bb41;
bb41: _27 = copy ((*_70).1: types::EpochId); _28 = copy Core.height; _29 = copy Core.view; _30 = copy (Core.tip.1: types::Hash32); _31 = copy (Core.tip.2: types::Hash32); _63 = no_retag copy Core.crypto; _71 = copy (_63.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _33 = &(*_71); _34 = &_3; _32 = <dyn crypto::Crypto as crypto::Crypto>::hash_payload(move _33, copy _34) => bb13;
bb42: unreachable;""",
    'authored': """()
bb0: _110 = const false; _109 = const false; _108 = const false; _110 = const true; _4 = copy Core.awaiting; switchInt(move _4) -> [0: bb1, otherwise: bb72];
bb1: _8 = &(*_1); _7 = propose::<impl Core>::leader_eligible(move _8) => bb2;
bb2: _6 = &_7; _5 = @Option::<Me>::is_none(move _6) => bb3;
bb3: switchInt(move _5) -> [0: bb4, otherwise: bb72];
bb4: _10 = &_3; _11 = &Core.body_budget; _9 = AvailableBody::admitted_to(move _10, copy _11) => bb5;
bb5: switchInt(move _9) -> [0: bb72, otherwise: bb6];
bb6: _16 = &_3; _15 = AvailableBody::source(move _16) => bb7;
bb7: _14 = AvailabilitySource::instance(copy _15) => bb8;
bb8: _13 = &_14; _17 = &Core.instance; _12 = <Hash32 as PartialEq>::ne(move _13, move _17) => bb9;
bb9: switchInt(move _12) -> [0: bb10, otherwise: bb72];
bb10: _22 = &_3; _21 = AvailableBody::source(move _22) => bb11;
bb11: _20 = AvailabilitySource::config(copy _21) => bb12;
bb12: _19 = &_20; _24 = &Core.cfg; _23 = &_24; _18 = <&HeightConfig as PartialEq>::ne(move _19, move _23) => bb13;
bb13: switchInt(move _18) -> [0: bb14, otherwise: bb72];
bb14: _26 = discriminant(Core.build); switchInt(move _26) -> [2: bb15, otherwise: bb72];
bb15: _25 = copy ((Core.build as Requested).0: u64); _27 = @reqOp(copy _2, copy _25); switchInt(move _27) -> [0: bb16, otherwise: bb72];
bb16: _30 = &Core.fresh_build; _29 = @Option::<FreshBuild>::as_ref(move _30) => bb17;
bb17: _31 = discriminant(_29); switchInt(move _31) -> [1: bb18, 0: bb72, otherwise: bb81];
bb18: _28 = copy ((_29 as Some).0: &machine::FreshBuild); _33 = &FreshBuild.authoring; _34 = discriminant((*_33)); switchInt(move _34) -> [1: bb19, 0: bb72, otherwise: bb81];
bb19: _32 = &((((*_33) as Some).0: (message::BlockHeader, @Option<message::TimeoutCert>)).0: message::BlockHeader); _35 = <BlockHeader as Clone>::clone(copy _32) => bb20;
bb20: _38 = &_3; _37 = AvailableBody::header(move _38) => bb21;
bb21: _36 = copy ((*_37).7: types::Hash32); (_35.7: types::Hash32) = move _36; _41 = &_35; _40 = &_41; _44 = &_3; _43 = AvailableBody::header(move _44) => bb22;
bb22: _42 = &_43; _39 = <&BlockHeader as PartialEq>::ne(move _40, move _42) => bb23;
bb23: switchInt(move _39) -> [0: bb24, otherwise: bb63];
bb24: _46 = copy (_35.2: u64); _47 = copy Core.height; _45 = @templateHeight(move _46, move _47); switchInt(move _45) -> [0: bb25, otherwise: bb63];
bb25: _49 = copy (_35.3: u64); _50 = copy Core.view; _48 = @originView(move _49, move _50); switchInt(move _48) -> [0: bb26, otherwise: bb63];
bb26: _52 = &(_35.1: types::EpochId); _106 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _111 = copy (_106.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _113 = copy _111 as *const () (PtrToPtr); _114 = copy _113 as usize (Transmute); _115 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _116 = BitAnd(copy _114, copy _115); _117 = Eq(copy _116, const 0_usize); assert(copy _117, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _114) success bb79;
bb27: switchInt(move _51) -> [0: bb28, otherwise: bb63];
bb28: _55 = &(_35.4: types::Hash32); _56 = &(Core.tip.1: types::Hash32); _54 = <Hash32 as PartialEq>::ne(move _55, move _56) => bb29;
bb29: switchInt(move _54) -> [0: bb30, otherwise: bb63];
bb30: _58 = &(_35.5: types::Hash32); _59 = &(Core.tip.2: types::Hash32); _57 = <Hash32 as PartialEq>::ne(move _58, move _59) => bb31;
bb31: switchInt(move _57) -> [0: bb32, otherwise: bb63];
bb32: _66 = &mut Core.fresh_build; _65 = @Option::<FreshBuild>::as_mut(move _66) => bb33;
bb33: _67 = const "exact source retained"; _64 = @Option::<&mut FreshBuild>::expect(move _65, move _67) => bb34;
bb34: _63 = &mut FreshBuild.authoring; _62 = @Option::<(BlockHeader, @Option<TimeoutCert>)>::take(move _63) => bb35;
bb35: _68 = const "exact template retained"; _61 = @Option::<(BlockHeader, @Option<TimeoutCert>)>::expect(move _62, move _68) => bb36;
bb36: _109 = const true; _60 = move (_61.1: @Option<message::TimeoutCert>); drop((_61.0: message::BlockHeader)) => bb37;
bb37: _72 = &mut Core.fresh_build; _71 = @Option::<FreshBuild>::as_mut(move _72) => bb38;
bb38: _70 = @Option::<&mut FreshBuild>::and_then::<ProposalAdmission, {closure on_payload_authored::{closure#0}}>(move _71, const ZeroSized: {closure on_payload_authored::{closure#0}}) => bb39;
bb39: _73 = discriminant(_70); switchInt(move _73) -> [1: bb40, 0: bb70, otherwise: bb81];
bb40: _108 = const true; _69 = move ((_70 as Some).0: proposal_admission::ProposalAdmission); _75 = &_69; _74 = ProposalAdmission::defer_reservation(move _75) => bb41;
bb41: switchInt(move _74) -> [0: bb47, otherwise: bb42];
bb42: _76 = copy ((Core.cfg.2: types::ChainParams).1: u64); _78 = copy (Core.local.6: u64); _77 = <u64 as std::cmp::Ord>::min(copy _76, move _78) => bb43;
bb43: _79 = @Option::<FreshBuild>::None; drop(Core.fresh_build) => bb44;
bb44: Core.fresh_build = move _79; _82 = copy Core.now; _81 = core::num::<impl u64>::saturating_add(move _82, copy _77) => bb46;
bb46: _80 = Build::IdleWait { req: copy _2, until: move _81 }; Core.build = move _80; goto -> bb68;
bb47: _86 = &_3; _107 = no_retag copy Core.crypto; _112 = copy (_107.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _87 = &(*_112); _85 = AvailableBody::hash(move _86, copy _87) => bb48;
bb48: _108 = const false; _88 = move _69; _84 = (move _85, move _88); _83 = @Option::<(Hash32, ProposalAdmission)>::Some(move _84); drop(Core.proposal_admission) => bb49;
bb49: Core.proposal_admission = move _83; _92 = &_60; _91 = @Option::<TimeoutCert>::as_ref(move _92) => bb51;
bb51: _90 = @Option::<&TimeoutCert>::filter::<{closure on_payload_authored::{closure#1}}>(move _91, const ZeroSized: {closure on_payload_authored::{closure#1}}) => bb52;
bb52: _93 = discriminant(_90); switchInt(move _93) -> [1: bb53, 0: bb58, otherwise: bb81];
bb53: _94 = copy ((_90 as Some).0: &message::TimeoutCert); _98 = &Core.alternate_tc; _97 = @Option::<Box<TimeoutCert>>::as_ref(move _98) => bb54;
bb54: _99 = {closure on_payload_authored::{closure#2}} { tc: copy _94 }; _96 = @Option::<&Box<TimeoutCert>>::filter::<{closure on_payload_authored::{closure#2}}>(move _97, move _99) => bb55;
bb55: _100 = discriminant(_96); switchInt(move _100) -> [1: bb56, 0: bb68, otherwise: bb81];
bb56: _95 = copy ((_96 as Some).0: &std::boxed::Box<message::TimeoutCert>); _101 = <Box<TimeoutCert> as Clone>::clone(copy _95) => bb57;
bb57: _89 = @Option::<Box<TimeoutCert>>::Some(move _101); goto -> bb59;
bb58: _89 = @Option::<Box<TimeoutCert>>::None; goto -> bb59;
bb59: _110 = const false; _103 = move _3; _109 = const false; _104 = move _60; _105 = move _89; _102 = propose::<impl Core>::propose_block(copy _1, move _103, move _104, move _105) => bb60;
bb60: _108 = const false; _109 = const false; drop(_35) => bb64;
bb61: _108 = const false; goto -> bb70;
bb62: _109 = const false; goto -> bb63;
bb63: drop(_35) => bb72;
bb64: return;
bb67: drop(_69) => bb61;
bb68: switchInt(copy _108) -> [0: bb61, otherwise: bb67];
bb69: drop(_60) => bb62;
bb70: switchInt(copy _109) -> [0: bb62, otherwise: bb69];
bb71: drop(_3) => bb64;
bb72: switchInt(copy _110) -> [0: bb64, otherwise: bb71];
bb79: _118 = copy _111 as *const () (PtrToPtr); _119 = copy _118 as usize (Transmute); _120 = Eq(copy _119, const 0_usize); _121 = BitAnd(copy _120, const true); _122 = Not(copy _121); assert(copy _122, "null reference produced") success bb80;
bb80: _53 = &((*_111).1: types::EpochId); _51 = <EpochId as PartialEq>::ne(move _52, move _53) => bb27;
bb81: unreachable;""",
    'authoredHigh': """bool
bb0: _4 = no_retag copy (*_2); _3 = &TimeoutCert.high_pqc; _0 = @Option::<Qc>::is_some(move _3) => bb1;
bb1: return;""",
    'authoredWitness': """bool
bb0: _4 = no_retag copy (_1.0: &message::TimeoutCert); _5 = no_retag copy (*_2); _6 = no_retag copy (*_5); _7 = copy (_6.0: std::ptr::Unique<message::TimeoutCert>) as *const message::TimeoutCert (BoxDerefTransmute); _8 = copy _7 as *const () (PtrToPtr); _9 = copy _8 as usize (Transmute); _10 = Sub(const <message::TimeoutCert as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _11 = BitAnd(copy _9, copy _10); _12 = Eq(copy _11, const 0_usize); assert(copy _12, "misaligned", const <message::TimeoutCert as std::mem::SizedTypeProperties>::ALIGN, copy _9) success bb2;
bb1: return;
bb2: _13 = copy _7 as *const () (PtrToPtr); _14 = copy _13 as usize (Transmute); _15 = Eq(copy _14, const 0_usize); _16 = BitAnd(copy _15, const true); _17 = Not(copy _16); assert(copy _17, "null reference produced") success bb3;
bb3: _3 = &(*_7); _0 = TimeoutCert::permits_fresh_with(copy _4, move _3) => bb1;""",
    'authoredAdmission': """@Option<ProposalAdmission>
bb0: _3 = &mut FreshBuild.admission; _0 = @Option::<ProposalAdmission>::take(move _3) => bb1;
bb1: return;""",
    'block': """()
bb0: _45 = const false; _44 = const false; _43 = const false; _45 = const true; _44 = const true; _43 = const true; _7 = &(*_1); _6 = propose::<impl Core>::leader_eligible(move _7) => bb1;
bb1: _8 = discriminant(_6); switchInt(move _8) -> [1: bb2, 0: bb3, otherwise: bb34];
bb2: _5 = copy ((_6 as Some).0: machine::Me); _9 = Build::Idle; Core.build = move _9; _10 = @Option::<FreshBuild>::None; drop(Core.fresh_build) => bb4;
bb3: drop(_4) => bb23;
bb4: Core.fresh_build = move _10; Core.repropose = const false; _12 = &_2; _42 = no_retag copy Core.crypto; _46 = copy (_42.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _13 = &(*_46); _11 = AvailableBody::hash(move _12, copy _13) => bb6;
bb6: _16 = &_2; _15 = <AvailableBody as Clone>::clone(move _16) => bb7;
bb7: _14 = proposal::<impl Core>::put_body(copy _1, copy _11, move _15) => bb8;
bb8: _18 = &mut Core.safety; _17 = @Option::<SafetyRecord>::as_mut(move _18) => bb9;
bb9: _19 = discriminant(_17); switchInt(move _19) -> [1: bb10, 0: bb21, otherwise: bb34];
bb10: _20 = move ((_17 as Some).0: &mut safety::SafetyRecord); _23 = &SafetyRecord.proposal; _22 = @Option::<RecordedProposal>::as_ref(move _23) => bb11;
bb11: _25 = &Core.view; _26 = &_11; _27 = &_3; _28 = &_4; _24 = {closure propose_block::{closure#0}} { self: move _25, bh: move _26, justify: move _27, exclusion: move _28 }; _21 = @Option::<&RecordedProposal>::is_none_or::<{closure propose_block::{closure#0}}>(move _22, move _24) => bb12;
bb12: switchInt(move _21) -> [0: bb16, otherwise: bb13];
bb13: _29 = @Option::<IndividualWire>::None; drop(SafetyRecord.proposal_signature) => bb14;
bb14: SafetyRecord.proposal_signature = move _29; goto -> bb16;
bb16: _32 = copy Core.view; _34 = &_3; _33 = <@Option<TimeoutCert> as Clone>::clone(move _34) => bb17;
bb17: _36 = &_4; _35 = <@Option<Box<TimeoutCert>> as Clone>::clone(move _36) => bb18;
bb18: _31 = RecordedProposal { view: move _32, block_hash: copy _11, justify: move _33, exclusion: move _35 }; _30 = @Option::<RecordedProposal>::Some(move _31); drop(SafetyRecord.proposal) => bb19;
bb19: SafetyRecord.proposal = move _30; goto -> bb21;
bb21: _37 = Core::persist(copy _1) => bb22;
bb22: _45 = const false; _39 = move _2; _44 = const false; _40 = move _3; _43 = const false; _41 = move _4; _38 = propose::<impl Core>::send_proposal(copy _1, copy _5, move _39, move _40, move _41) => bb35;
bb23: drop(_3) => bb24;
bb24: drop(_2) => bb25;
bb25: return;
bb34: unreachable;
bb35: goto -> bb25;""",
    'blockRecord': """bool
bb0: _4 = copy RecordedProposal.view; _11 = no_retag copy (_1.0: &u64); _5 = copy (*_11); _3 = Ne(move _4, move _5); switchInt(move _3) -> [0: bb1, otherwise: bb5];
bb1: _7 = &RecordedProposal.block_hash; _12 = no_retag copy (_1.1: &types::Hash32); _6 = <Hash32 as PartialEq>::ne(move _7, copy _12) => bb2;
bb2: switchInt(move _6) -> [0: bb3, otherwise: bb5];
bb3: _9 = &RecordedProposal.justify; _13 = no_retag copy (_1.2: &@Option<message::TimeoutCert>); _8 = <@Option<TimeoutCert> as PartialEq>::ne(move _9, copy _13) => bb4;
bb4: switchInt(move _8) -> [0: bb6, otherwise: bb5];
bb5: _0 = const true; goto -> bb7;
bb6: _10 = &RecordedProposal.exclusion; _14 = no_retag copy (_1.3: &@Option<std::boxed::Box<message::TimeoutCert>>); _0 = <@Option<Box<TimeoutCert>> as PartialEq>::ne(move _10, copy _14) => bb7;
bb7: return;""",
    'send': """()
bb0: _162 = const false; _161 = const false; _160 = const false; _159 = const false; _158 = const false; _155 = const false; _157 = const false; _156 = const false; _162 = const true; _161 = const true; _160 = const true; _8 = &Core.safety; _7 = @Option::<SafetyRecord>::as_ref(move _8) => bb1;
bb1: _6 = @Option::<&SafetyRecord>::and_then::<Qc, {closure send_proposal::{closure#0}}>(move _7, const ZeroSized: {closure send_proposal::{closure#0}}) => bb2;
bb2: _159 = const true; _10 = &_3; _149 = no_retag copy Core.crypto; _163 = copy (_149.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _11 = &(*_163); _9 = AvailableBody::hash(move _10, copy _11) => bb3;
bb3: _150 = no_retag copy Core.crypto; _164 = copy (_150.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _13 = &(*_164); _15 = &_4; _14 = @Option::<TimeoutCert>::as_ref(move _15) => bb4;
bb4: _17 = &_6; _16 = @Option::<Qc>::as_ref(move _17) => bb5;
bb5: _19 = &_5; _18 = @Option::<Box<TimeoutCert>>::as_deref(move _19) => bb6;
bb6: _12 = att_digest(copy _13, move _14, move _16, move _18) => bb7;
bb7: _21 = &Core.instance; _151 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _165 = copy (_151.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _178 = copy _165 as *const () (PtrToPtr); _179 = copy _178 as usize (Transmute); _180 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _181 = BitAnd(copy _179, copy _180); _182 = Eq(copy _181, const 0_usize); assert(copy _182, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _179) success bb103;
bb8: _30 = &Core.safety; _29 = @Option::<SafetyRecord>::as_ref(move _30) => bb9;
bb9: _32 = &Core.view; _33 = &_9; _34 = &_4; _35 = &_5; _31 = {closure send_proposal::{closure#1}} { self: move _32, bh: move _33, justify: move _34, exclusion: move _35 }; _28 = @Option::<&SafetyRecord>::filter::<{closure send_proposal::{closure#1}}>(move _29, move _31) => bb10;
bb10: _27 = @Option::<&SafetyRecord>::and_then::<IndividualWire, {closure send_proposal::{closure#2}}>(move _28, const ZeroSized: {closure send_proposal::{closure#2}}) => bb11;
bb11: _37 = discriminant(_27); switchInt(move _37) -> [1: bb12, 0: bb13, otherwise: bb107];
bb12: _38 = move ((_27 as Some).0: types::signatures::IndividualWire); _158 = const true; _36 = move _38; goto -> bb52;
bb13: _43 = &(*_1); _42 = proposal::<impl Core>::certified_results(move _43, copy _9) => bb14;
bb14: _41 = &_42; _40 = @Vec::<Hash32>::is_empty(move _41) => bb15;
bb15: switchInt(move _40) -> [0: bb17, otherwise: bb16];
bb16: drop(_42) => bb19;
bb17: drop(_42) => bb18;
bb18: _39 = const true; goto -> bb22;
bb19: _46 = &_4; _45 = @Option::<TimeoutCert>::as_ref(move _46) => bb20;
bb20: _44 = @Option::<&TimeoutCert>::and_then::<&Qc, {closure send_proposal::{closure#3}}>(move _45, const ZeroSized: {closure send_proposal::{closure#3}}) => bb21;
bb21: _48 = &Core.instance; _49 = &Core.height; _152 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _166 = copy (_152.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _173 = copy _166 as *const () (PtrToPtr); _174 = copy _173 as usize (Transmute); _175 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _176 = BitAnd(copy _174, copy _175); _177 = Eq(copy _176, const 0_usize); assert(copy _177, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _174) success bb102;
bb22: _53 = copy _39; switchInt(move _53) -> [0: bb25, otherwise: bb23];
bb23: _54 = copy Me.slot; _55 = SigningKind::Proposal; _56 = copy Core.height; _57 = copy Core.view; _59 = &_20; _58 = <@Vec<u8> as Deref>::deref(copy _59) => bb24;
bb24: _52 = Core::sign(copy _1, move _54, move _55, move _56, move _57, copy _58) => bb108;
bb25: _62 = &Core.proposal_admission; _61 = @Option::<(Hash32, ProposalAdmission)>::as_ref(move _62) => bb26;
bb26: _64 = &_9; _63 = {closure send_proposal::{closure#5}} { bh: move _64 }; _60 = @Option::<&(Hash32, ProposalAdmission)>::filter::<{closure send_proposal::{closure#5}}>(move _61, move _63) => bb27;
bb27: _65 = discriminant(_60); switchInt(move _65) -> [1: bb28, 0: bb39, otherwise: bb107];
bb28: _153 = no_retag copy ((_60 as Some).0: &(types::Hash32, proposal_admission::ProposalAdmission)); _66 = &((*_153).1: proposal_admission::ProposalAdmission); _68 = copy Core.instance; _154 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _167 = copy (_154.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _168 = copy _167 as *const () (PtrToPtr); _169 = copy _168 as usize (Transmute); _170 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _171 = BitAnd(copy _169, copy _170); _172 = Eq(copy _171, const 0_usize); assert(copy _172, "misaligned", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _169) success bb101;
bb29: _72 = copy ((*_73).6: types::Hash32); _77 = &_3; _76 = AvailableBody::header(move _77) => bb30;
bb30: _75 = copy ((*_76).4: types::Hash32); _80 = &_3; _79 = AvailableBody::header(move _80) => bb31;
bb31: _78 = copy ((*_79).5: types::Hash32); _83 = &_3; _82 = AvailableBody::payload(move _83) => bb32;
bb32: _81 = <ByteSequence<SharedBytes<PayloadDomain>> as Clone>::clone(copy _82) => bb33;
bb33: _67 = ProposalSigningRequest { instance: move _68, epoch: move _69, height: move _70, view: move _71, block_hash: copy _9, payload_hash: move _72, parent_hash: move _75, parent_result: move _78, attachments_digest: copy _12, certified: const false, payload: move _81 }; _88 = &Core.keys; _87 = <@Vec<machine::LocalKey> as Deref>::deref(move _88) => bb34;
bb34: _89 = copy Me.slot; _86 = core::slice::<impl [machine::LocalKey]>::get::<usize>(copy _87, move _89) => bb35;
bb35: _85 = @Option::<&machine::LocalKey>::and_then::<&Arc<dyn Signer>, {closure send_proposal::{closure#6}}>(move _86, const ZeroSized: {closure send_proposal::{closure#6}}) => bb36;
bb36: _91 = &_67; _90 = {closure send_proposal::{closure#7}} { request: move _91, admission: copy _66 }; _84 = @Option::<&Arc<dyn Signer>>::map::<std::result::Result<IndividualWire, SigningError>, {closure send_proposal::{closure#7}}>(move _85, move _90) => bb37;
bb37: _92 = {closure send_proposal::{closure#8}} { self: copy _1 }; _52 = @Option::<std::result::Result<IndividualWire, SigningError>>::and_then::<IndividualWire, {closure send_proposal::{closure#8}}>(copy _84, move _92) => bb38;
bb38: drop(_67) => bb42;
bb39: _95 = &_3; _94 = <AvailableBody as Clone>::clone(move _95) => bb40;
bb40: _93 = propose::<impl Core>::request_proposal_admission(copy _1, copy _9, move _94) => bb41;
bb41: _52 = @Option::<IndividualWire>::None; goto -> bb42;
bb42: _98 = discriminant(_52); switchInt(move _98) -> [1: bb44, 0: bb43, otherwise: bb107];
bb43: _96 = @Option::<Hash32>::Some(copy _9); Core.resend_recorded = move _96; _158 = const false; drop(_20) => bb73;
bb44: _97 = move ((_52 as Some).0: types::signatures::IndividualWire); _100 = &mut Core.safety; _99 = @Option::<SafetyRecord>::as_mut(move _100) => bb45;
bb45: _101 = discriminant(_99); switchInt(move _101) -> [1: bb46, 0: bb50, otherwise: bb107];
bb46: _102 = move ((_99 as Some).0: &mut safety::SafetyRecord); _105 = &_97; _104 = <IndividualWire as Clone>::clone(move _105) => bb47;
bb47: _103 = @Option::<IndividualWire>::Some(move _104); drop(SafetyRecord.proposal_signature) => bb48;
bb48: SafetyRecord.proposal_signature = move _103; goto -> bb50;
bb50: _106 = Core::persist(copy _1) => bb51;
bb51: _158 = const true; _36 = move _97; goto -> bb52;
bb52: _107 = @Option::<ProposalRecovery>::None; Core.proposal_recovery = move _107; _108 = @Option::<(Hash32, ProposalAdmission)>::None; drop(Core.proposal_admission) => bb53;
bb53: Core.proposal_admission = move _108; _109 = @Option::<Hash32>::None; Core.resend_recorded = move _109; _111 = copy Core.instance; _112 = copy Core.height; _113 = copy Core.view; _116 = &_3; _115 = AvailableBody::header(move _116) => bb55;
bb55: _114 = <BlockHeader as Clone>::clone(copy _115) => bb56;
bb56: _161 = const false; _117 = move _4; _160 = const false; _118 = move _5; _159 = const false; _119 = move _6; _158 = const false; _120 = move _36; _155 = const true; _110 = message::Proposal { instance: move _111, height: move _112, view: move _113, header: move _114, justify: move _117, exclusion: move _118, parent_qc: move _119, sig: move _120 }; _122 = &(*_1); _121 = Core::recipients(move _122, const true) => bb57;
bb57: _157 = const true; _125 = &_121; _124 = <@Vec<types::PublicKey> as Clone>::clone(move _125) => bb58;
bb58: _156 = const true; _130 = &_110; _129 = <message::Proposal as Clone>::clone(move _130) => bb59;
bb59: _133 = &_3; _132 = AvailableBody::availability(move _133) => bb60;
bb60: _131 = <ByteSequence<SharedBytes<AvailabilityDomain>> as Clone>::clone(copy _132) => bb61;
bb61: _128 = ProposalMessage { proposal: move _129, availability: move _131 }; _127 = Box::<ProposalMessage>::new(move _128) => bb62;
bb62: _126 = WireMessage::Proposal(move _127); _156 = const false; _123 = Core::broadcast(copy _1, move _124, move _126) => bb63;
bb63: _156 = const false; _135 = &mut Core.out; _157 = const false; _137 = move _121; _162 = const false; _138 = move _3; _136 = Action::DisseminatePayload { peers: move _137, body: move _138 }; _134 = @Vec::<Action>::push(move _135, move _136) => bb64;
bb64: _141 = &_110; _140 = <message::Proposal as Clone>::clone(move _141) => bb65;
bb65: _139 = @Option::<message::Proposal>::Some(move _140); drop((Core.mine.0: @Option<message::Proposal>)) => bb66;
bb66: (Core.mine.0: @Option<message::Proposal>) = move _139; _143 = copy Core.now; _142 = @Option::<u64>::Some(move _143); Core.proposal_sent_at = move _142; _145 = &Core.proposal; _144 = @Option::<machine::Held>::@heldOp(move _145) => bb68;
bb68: switchInt(move _144) -> [0: bb70, otherwise: bb69];
bb69: _147 = @Option::<&types::PublicKey>::None; _155 = const false; _148 = move _110; _146 = proposal::<impl Core>::accept_proposal(copy _1, move _147, move _148, copy _9, copy _12) => bb109;
bb70: _157 = const false; switchInt(copy _155) -> [0: bb71, otherwise: bb85];
bb71: _155 = const false; _158 = const false; drop(_20) => bb72;
bb72: _159 = const false; goto -> bb77;
bb73: drop(_6) => bb74;
bb74: _159 = const false; drop(_5) => bb75;
bb75: drop(_4) => bb76;
bb76: drop(_3) => bb77;
bb77: return;
bb85: drop(_110) => bb71;
bb101: _193 = copy _167 as *const () (PtrToPtr); _194 = copy _193 as usize (Transmute); _195 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _196 = Eq(copy _194, const 0_usize); _197 = BitAnd(copy _196, copy _195); _198 = Not(copy _197); assert(copy _198, "null pointer dereference occurred") success bb106;
bb102: _188 = copy _166 as *const () (PtrToPtr); _189 = copy _188 as usize (Transmute); _190 = Eq(copy _189, const 0_usize); _191 = BitAnd(copy _190, const true); _192 = Not(copy _191); assert(copy _192, "null reference produced") success bb105;
bb103: _183 = copy _165 as *const () (PtrToPtr); _184 = copy _183 as usize (Transmute); _185 = Eq(copy _184, const 0_usize); _186 = BitAnd(copy _185, const true); _187 = Not(copy _186); assert(copy _187, "null reference produced") success bb104;
bb104: _22 = &((*_165).1: types::EpochId); _23 = copy Core.height; _24 = copy Core.view; _25 = &_9; _26 = &_12; _20 = prop_preimage(copy _21, copy _22, move _23, move _24, copy _25, copy _26) => bb8;
bb105: _50 = &((*_166).1: types::EpochId); _51 = &_9; _47 = {closure send_proposal::{closure#4}} { self: move _48, bh: move _49 }; _39 = @Option::<&Qc>::is_some_and::<{closure send_proposal::{closure#4}}>(move _44, move _47) => bb110;
bb106: _69 = copy ((*_167).1: types::EpochId); _70 = copy Core.height; _71 = copy Core.view; _74 = &_3; _73 = AvailableBody::header(move _74) => bb29;
bb107: unreachable;
bb108: goto -> bb42;
bb109: goto -> bb70;
bb110: goto -> bb22;""",
    'sendParent': """@Option<Qc>
bb0: _3 = &SafetyRecord.parent_commit_qc; _0 = <@Option<Qc> as Clone>::clone(move _3) => bb1;
bb1: return;""",
    'sendRetained': """bool
bb0: _6 = no_retag copy (*_2); _4 = &SafetyRecord.proposal; _3 = @Option::<RecordedProposal>::as_ref(move _4) => bb1;
bb1: _7 = no_retag copy (_1.0: &u64); _8 = no_retag copy (_1.1: &types::Hash32); _9 = no_retag copy (_1.2: &@Option<message::TimeoutCert>); _10 = no_retag copy (_1.3: &@Option<std::boxed::Box<message::TimeoutCert>>); _5 = {closure send_proposal::{closure#1}::{closure#0}} { self: copy _7, bh: copy _8, justify: copy _9, exclusion: copy _10 }; _0 = @Option::<&RecordedProposal>::is_some_and::<{closure send_proposal::{closure#1}::{closure#0}}>(move _3, move _5) => bb2;
bb2: return;""",
    'sendRetainedMatch': """bool
bb0: _4 = copy RecordedProposal.view; _11 = no_retag copy (_1.0: &u64); _5 = copy (*_11); _3 = Eq(move _4, move _5); switchInt(move _3) -> [0: bb6, otherwise: bb1];
bb1: _7 = &RecordedProposal.block_hash; _12 = no_retag copy (_1.1: &types::Hash32); _6 = <Hash32 as PartialEq>::eq(move _7, copy _12) => bb2;
bb2: switchInt(move _6) -> [0: bb6, otherwise: bb3];
bb3: _9 = &RecordedProposal.justify; _13 = no_retag copy (_1.2: &@Option<message::TimeoutCert>); _8 = <@Option<TimeoutCert> as PartialEq>::eq(move _9, copy _13) => bb4;
bb4: switchInt(move _8) -> [0: bb6, otherwise: bb5];
bb5: _10 = &RecordedProposal.exclusion; _14 = no_retag copy (_1.3: &@Option<std::boxed::Box<message::TimeoutCert>>); _0 = <@Option<Box<TimeoutCert>> as PartialEq>::eq(move _10, copy _14) => bb7;
bb6: _0 = const false; goto -> bb7;
bb7: return;""",
    'sendSignature': """@Option<IndividualWire>
bb0: _3 = &SafetyRecord.proposal_signature; _0 = <@Option<IndividualWire> as Clone>::clone(move _3) => bb1;
bb1: return;""",
    'sendHigh': """@Option<&Qc>
bb0: _3 = &TimeoutCert.high_pqc; _0 = @Option::<Qc>::as_ref(move _3) => bb1;
bb1: return;""",
    'sendCertified': """bool
bb0: _4 = &Qc.kind; _5 = const machine::propose::<impl machine::Core>::send_proposal::{closure#4}::promoted[0]; _3 = <VoteKind as PartialEq>::eq(move _4, move _5) => bb1;
bb1: switchInt(move _3) -> [0: bb8, otherwise: bb2];
bb2: _7 = &Qc.instance; _14 = no_retag copy (_1.0: &types::Hash32); _6 = <Hash32 as PartialEq>::eq(move _7, copy _14) => bb3;
bb3: switchInt(move _6) -> [0: bb8, otherwise: bb4];
bb4: _9 = &Qc.epoch; _15 = no_retag copy (_1.2: &types::EpochId); _8 = <EpochId as PartialEq>::eq(move _9, copy _15) => bb5;
bb5: switchInt(move _8) -> [0: bb8, otherwise: bb6];
bb6: _11 = copy Qc.height; _16 = no_retag copy (_1.1: &u64); _12 = copy (*_16); _10 = Eq(move _11, move _12); switchInt(move _10) -> [0: bb8, otherwise: bb7];
bb7: _13 = &Qc.block_hash; _17 = no_retag copy (_1.3: &types::Hash32); _0 = <Hash32 as PartialEq>::eq(move _13, copy _17) => bb9;
bb8: _0 = const false; goto -> bb9;
bb9: return;""",
    'sendAdmission': """bool
bb0: _4 = no_retag copy (*_2); _3 = &((*_4).0: types::Hash32); _5 = no_retag copy (_1.0: &types::Hash32); _0 = <Hash32 as PartialEq>::eq(copy _3, copy _5) => bb1;
bb1: return;""",
    'sendSigner': """@Option<&Arc<dyn Signer>>
bb0: _3 = &((*_2).1: @Option<std::sync::Arc<dyn crypto::Signer>>); _0 = @Option::<Arc<dyn Signer>>::as_ref(move _3) => bb1;
bb1: return;""",
    'sendSign': """std::result::Result<IndividualWire, SigningError>
bb0: _3 = <Arc<dyn Signer> as Deref>::deref(copy _2) => bb1;
bb1: _4 = no_retag copy (_1.0: &proposal_admission::ProposalSigningRequest); _5 = no_retag copy (_1.1: &proposal_admission::ProposalAdmission); _0 = <dyn Signer as Signer>::sign_proposal(copy _3, copy _4, copy _5) => bb2;
bb2: return;""",
    'sendOutcome': """@Option<IndividualWire>
bb0: _6 = no_retag copy (_1.0: &mut machine::Core); _3 = SigningKind::Proposal; _7 = no_retag copy (_1.0: &mut machine::Core); _4 = copy Core.height; _8 = no_retag copy (_1.0: &mut machine::Core); _5 = copy Core.view; _0 = Core::signing_outcome(copy _6, move _3, move _4, move _5, copy _2) => bb1;
bb1: return;""",
    'resend': """()
bb0: _28 = const false; _30 = const false; _29 = const false; _2 = copy Core.resend_recorded; _4 = discriminant(_2); switchInt(move _4) -> [1: bb1, 0: bb14, otherwise: bb22];
bb1: _3 = copy ((_2 as Some).0: types::Hash32); _7 = &(*_1); _6 = Core::signer(move _7) => bb2;
bb2: _8 = discriminant(_6); switchInt(move _8) -> [1: bb3, 0: bb14, otherwise: bb22];
bb3: _5 = copy ((_6 as Some).0: machine::Me); _13 = &Core.safety; _12 = @Option::<SafetyRecord>::as_ref(move _13) => bb4;
bb4: _11 = @Option::<&SafetyRecord>::and_then::<RecordedProposal, {closure resend_recorded_proposal::{closure#0}}>(move _12, const ZeroSized: {closure resend_recorded_proposal::{closure#0}}) => bb5;
bb5: _15 = &Core.view; _16 = &_3; _14 = {closure resend_recorded_proposal::{closure#1}} { self: move _15, bh: move _16 }; _10 = @Option::<RecordedProposal>::filter::<{closure resend_recorded_proposal::{closure#1}}>(move _11, move _14) => bb6;
bb6: _17 = discriminant(_10); switchInt(move _17) -> [1: bb7, 0: bb14, otherwise: bb22];
bb7: _29 = const true; _30 = const true; _9 = move ((_10 as Some).0: safety::RecordedProposal); _21 = &Core.blocks; _22 = &_3; _20 = BTreeMap::<Hash32, AvailableBody>::get::<Hash32>(move _21, copy _22) => bb8;
bb8: _19 = @Option::<&AvailableBody>::cloned(move _20) => bb9;
bb9: _23 = discriminant(_19); switchInt(move _23) -> [1: bb10, 0: bb11, otherwise: bb22];
bb10: _28 = const true; _18 = move ((_19 as Some).0: availability::artifact::custody::AvailableBody); _28 = const false; _25 = move _18; _30 = const false; _26 = move RecordedProposal.justify; _29 = const false; _27 = move RecordedProposal.exclusion; _24 = propose::<impl Core>::send_proposal(copy _1, copy _5, move _25, move _26, move _27) => bb12;
bb11: drop(_9) => bb13;
bb12: _28 = const false; _29 = const false; _30 = const false; goto -> bb14;
bb13: _29 = const false; _30 = const false; goto -> bb14;
bb14: return;
bb22: unreachable;""",
    'resendRecord': """@Option<RecordedProposal>
bb0: _3 = &SafetyRecord.proposal; _0 = <@Option<RecordedProposal> as Clone>::clone(move _3) => bb1;
bb1: return;""",
    'resendMatch': """bool
bb0: _4 = copy RecordedProposal.view; _7 = no_retag copy (_1.0: &u64); _5 = copy (*_7); _3 = @resendView(move _4, move _5); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _6 = &RecordedProposal.block_hash; _8 = no_retag copy (_1.1: &types::Hash32); _0 = <Hash32 as PartialEq>::@resendHash(move _6, copy _8) => bb3;
bb2: _0 = const false; goto -> bb3;
bb3: return;""",
    'highTcWriters': """restart.rs::restore_round | _ = &mut Core.high_tc;
round.rs::enter_height | drop(Core.high_tc);
round.rs::enter_height | Core.high_tc = move _;
round.rs::enter_height | Core.high_tc = move _;
timeout.rs::on_verified_tc | _ = &mut Core.high_tc;
restart.rs::blank | Core { high_tc: move _ }
entry | proposal.rs::check_justify | on_verified_tc | const true
entry | timeout.rs::try_form_tc | on_verified_tc | const false
entry | timeout.rs::on_tc | on_verified_tc | const false""",
    'calls': """proposal.rs::on_proposal | accept_proposal(copy _, move _, move _, copy _, copy _)
propose.rs::build_tick | request_build(copy _)
propose.rs::build_tick | request_build(copy _)
propose.rs::on_control_witness_built | request_authoring(copy _, copy _, copy _, copy _)
propose.rs::on_payload_authored | propose_block(copy _, move _, move _, move _)
propose.rs::on_payload_ready | request_build(copy _)
propose.rs::on_proposal_admission_recovered | resend_recorded_proposal(copy _)
propose.rs::propose | propose_block(copy _, copy _, move _, move _)
propose.rs::propose | request_build(copy _)
propose.rs::propose_block | send_proposal(copy _, copy _, move _, move _, move _)
propose.rs::resend_recorded_proposal | send_proposal(copy _, copy _, move _, move _, move _)
propose.rs::retry_excluded_high | request_build(copy _)
propose.rs::send_proposal | accept_proposal(copy _, move _, move _, copy _, copy _)
propose.rs::try_repropose | propose_block(copy _, move _, move _, move _)
propose.rs::wait_for_work | request_build(copy _)
restart.rs::restore_round | propose(copy _)
round.rs::enter_height | propose(copy _)
sync.rs::after_body | resend_recorded_proposal(copy _)
sync.rs::after_body | try_repropose(copy _)
timeout.rs::advance_to | propose(copy _)
timers.rs::rebroadcast | resend_recorded_proposal(copy _)""",
    'stateWriters': """proposal.rs::try_prepare | _ = &mut Core.safety;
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
propose.rs::propose_block | _ = &mut Core.safety;
propose.rs::send_proposal | _ = &mut Core.safety;
restart.rs::restore_round | drop(Core.safety);
restart.rs::restore_round | Core.safety = move _;
restart.rs::restore_round | Core.safety = move _;
round.rs::commit_height | Core.build = move _;
round.rs::commit_height | drop(Core.fresh_build);
round.rs::commit_height | Core.fresh_build = move _;
round.rs::commit_height | Core.fresh_build = move _;
round.rs::reset_view | Core.build = move _;
round.rs::reset_view | drop(Core.fresh_build);
round.rs::reset_view | Core.fresh_build = move _;
round.rs::reset_view | Core.fresh_build = move _;
round.rs::select_keys | drop(Core.safety);
round.rs::select_keys | Core.safety = move _;
round.rs::select_keys | Core.safety = move _;
round.rs::select_keys | drop(Core.safety);
round.rs::select_keys | Core.safety = move _;
round.rs::select_keys | Core.safety = move _;
timeout.rs::sign_timeout | _ = &mut Core.safety;
votes.rs::record_vote | _ = &mut Core.safety;
mod.rs::persist | _ = &mut Core.safety;
propose.rs::request_authoring | drop(FreshBuild.authoring);
propose.rs::request_authoring | FreshBuild.authoring = move _;
propose.rs::request_authoring | FreshBuild.authoring = move _;
propose.rs::on_payload_authored | _ = &mut FreshBuild.authoring;
propose.rs::propose_block | drop(SafetyRecord.proposal);
propose.rs::propose_block | SafetyRecord.proposal = move _;
propose.rs::propose_block | SafetyRecord.proposal = move _;
former | drop(SafetyRecord.proposal) -> [return: bb18, unwind terminate(cleanup)];
predecessor::give_back | drop(SafetyRecord.proposal);
predecessor::give_back | drop(SafetyRecord.proposal) -> [return: bb90, unwind terminate(cleanup)];
predecessor::give_back | drop(SafetyRecord.proposal);
predecessor::give_back | drop(SafetyRecord.proposal) -> [return: bb113, unwind terminate(cleanup)];""",
    'frame': """broadcast
certified_results
certified_results::{closure#0}
certified_results::{closure#1}
config
is_local_key
is_local_key::{closure#0}
leader_eligible
leader_eligible::{closure#0}
leader_eligible::{closure#1}
leader_eligible::{closure#2}
local_fault
member_key
persist
propose_block::{closure#0}
put_body
recipients
recipients_of
recipients_of::{closure#0}
recipients_of::{closure#1}
recipients_of::{closure#2}
request_proposal_admission
request_proposal_admission::{closure#0}
send_proposal::{closure#0}
send_proposal::{closure#1}
send_proposal::{closure#1}::{closure#0}
send_proposal::{closure#2}
send_proposal::{closure#3}
send_proposal::{closure#4}
send_proposal::{closure#5}
send_proposal::{closure#6}
send_proposal::{closure#7}
send_proposal::{closure#8}
sign
signer
signer::{closure#0}
signing_outcome""",
}


LEAN_OPS = common.LEAN_OPS
BOOL_TESTS = {"is_none": "Option.isNone", "is_some": "Option.isSome"}


def _lean_strings(rows):
    return "[\n  " + ",\n  ".join('"' + row.replace("\\", "\\\\").replace('"', '\\"') + '"' for row in rows) + "]"


def render(ops, actual):
    o = {}
    for name, value in ops.items():
        if name in ("recordedBlocks", "ignoreLock", "proposeOffset", "reproposeOffset", "authoringOffset"):
            o[name] = value
        elif name == "heldOp":
            o[name] = BOOL_TESTS[value]
        else:
            o[name] = LEAN_OPS[value]
    o["highTcWriters"] = _lean_strings(actual["highTcWriters"].splitlines())
    o["callSites"] = _lean_strings(actual["calls"].splitlines())
    o["stateWriters"] = _lean_strings(actual["stateWriters"].splitlines())
    o["frame"] = _lean_strings(actual["frame"].splitlines())
    return LEAN_TEMPLATE.format(**o)


LEAN_TEMPLATE = """-- Generated by scripts/formal/sumeragi_own_proposal_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledJustifyProgram

/-! # Compiled own-proposal path

The normal-return projection of the reviewed MIR of `leader_eligible`, `propose`,
`try_repropose`, `request_authoring`, `on_payload_authored`, `propose_block`,
`send_proposal` and `resend_recorded_proposal` (`machine/propose.rs`) with their
closures: which block and which justification reach `send_proposal(me, block,
justify)`, and the call `accept_proposal(None, proposal, bh, ad)` it ends with.
`accept_proposal` itself is `CompiledJustifyProgram.accept`.

Bodies are identities; `AvailableBody::hash(&block, crypto)` is the observed
function `hash`, and `blocks.get(&k).cloned()` the observed function `blocks`.
Results of other calls are observations: `Core::signer`, `rnd.leader()`, the
retained proposal signature, the fresh signature (`sign`, `sign_proposal`, or none
after `request_proposal_admission`), and the body and template checks of
`on_payload_authored`.

Read from the MIR: the leader test `{leaderOp}`, the recorded-proposal test
`{recordedOp}` and its `MS1` constant `{recordedBlocks}`, the timeout test `{timeoutOp}`,
the view-zero tests `{proposeZero}` (`propose`) and `{authoringZero}`
(`request_authoring`), the TC filters `checked_add({proposeOffset}) {proposeEq}`,
`checked_add({reproposeOffset}) {reproposeEq}` and `checked_add({authoringOffset}) {authoringEq}`,
the `MS10a` lock constant `{ignoreLock}`, the request test `{reqOp}`, the template
height and origin-view tests `{templateHeight}` and `{originView}`, the held-proposal
test `{heldOp}`, and the resend filter `{resendView}` / `{resendHash}`. -/
namespace Sumeragi.CompiledOwnProposalProgram

open CompiledJustifyProgram
open VotePool (QC)

/-- `Me`: the signing slot and the committee index. -/
structure Me where
  slot : Nat
  index : Nat
  deriving DecidableEq, Repr

/-- `cfg!(sumeragi_mutation = "MS1")` in `leader_eligible`: a proposal recorded at the
view does not block a new one. -/
def recordedAllowed : Bool := {recordedBlocks}

/-- `cfg!(sumeragi_mutation = "MS10a")` in `propose`: the TC's PrepareQC is ignored. -/
def ignoreLock : Bool := {ignoreLock}

/-- `u64::checked_add`. -/
def checkedAdd (a b : UInt64) : Option UInt64 :=
  if a.toNat + b.toNat < UInt64.size then some (a + b) else none

/-- Observations of `leader_eligible()`. -/
structure EligibleIn where
  /-- `Core::signer()`. -/
  signer : Option Me
  /-- `Core.view`. -/
  view : UInt64
  /-- The view of the record's `proposal`, if a record and a proposal exist. -/
  recorded : Option UInt64
  /-- `rnd.leader()`. -/
  leader : Nat
  /-- `Core.timeout_view`. -/
  timeoutView : Option UInt64
  deriving DecidableEq, Repr

/-- `leader_eligible`: the signer if it leads the view, has not timed out of it and
has recorded no proposal at it. -/
def leaderEligible (i : EligibleIn) : Option Me :=
  match i.signer with
  | none => none
  | some me =>
    if (i.leader {leaderOp} me.index) && i.timeoutView.all (fun t => decide (t {timeoutOp} i.view)) then
      if i.recorded.any (fun w => decide (w {recordedOp} i.view)) then
        (if recordedAllowed then some me else none)
      else some me
    else none

/-- `propose`'s TC filter `tc.view.checked_add(1) == Some(view)`. -/
def proposeNext (tc : TcHead) (view : UInt64) : Bool := checkedAdd tc.view {proposeOffset} {proposeEq} some view

/-- What `propose` does. -/
inductive ProposeOut where
  /-- Return: not eligible, or above view zero without `TC(view − 1)` in `high_tc`. -/
  | idle
  /-- View zero: `Build::Scheduled`. -/
  | schedule
  /-- `propose_block(body, justify)`. -/
  | block (body : Nat) (justify : Option TcHead)
  /-- `repropose = true; want(q.block_hash)`: the re-proposal's body is missing. -/
  | fetch (q : QC)
  /-- `request_build()`: a fresh build. -/
  | build
  deriving DecidableEq, Repr

/-- Observations of one `propose()` call. -/
structure ProposeIn where
  /-- `leader_eligible()`. -/
  eligible : Option Me
  /-- `Core.view`. -/
  view : UInt64
  /-- `Core.high_tc`. -/
  highTc : Option TcHead
  /-- `blocks.get(&k).cloned()`. -/
  blocks : Nat → Option Nat

/-- `propose` (§6.10). -/
def propose (i : ProposeIn) : ProposeOut :=
  match i.eligible with
  | none => .idle
  | some _ =>
    if i.view {proposeZero} 0 then .schedule else
    match i.highTc.filter (fun tc => proposeNext tc i.view) with
    | none => .idle
    | some tc =>
      match tc.high.filter (fun _ => !ignoreLock) with
      | some q =>
        match i.blocks q.fields.value.blockHash with
        | some body => .block body (some tc)
        | none => .fetch q
      | none => .build

/-- `try_repropose`'s view test `tc.view.checked_add(1) == Some(view)`. -/
def reproposeNext (tc : TcHead) (view : UInt64) : Bool := checkedAdd tc.view {reproposeOffset} {reproposeEq} some view

/-- Observations of one `try_repropose()` call. -/
structure ReproposeIn where
  /-- `Core.high_tc`. -/
  highTc : Option TcHead
  /-- `blocks.get(&k).cloned()`. -/
  blocks : Nat → Option Nat
  /-- `Core.view`, read after the body lookup. -/
  view : UInt64

/-- `try_repropose`: `propose_block(body, Some(tc))` for the body of `tc`'s PrepareQC. -/
def tryRepropose (i : ReproposeIn) : Option (Nat × Option TcHead) :=
  match i.highTc with
  | none => none
  | some tc =>
    match tc.high.bind (fun q => i.blocks q.fields.value.blockHash) with
    | none => none
    | some body => if reproposeNext tc i.view then some (body, some tc) else none

/-- `request_authoring`'s TC filter. -/
def authoringNext (tc : TcHead) (view : UInt64) : Bool := checkedAdd tc.view {authoringOffset} {authoringEq} some view

/-- Observations of one `request_authoring` call. -/
structure AuthoringIn where
  /-- `leader_eligible()`. -/
  eligible : Option Me
  /-- `Core.view`, also stored as the template's `origin_view`. -/
  view : UInt64
  /-- `Core.high_tc`. -/
  highTc : Option TcHead

/-- `request_authoring`: the justification stored with the header template in
`fresh_build.authoring`, or `none` when it returns first. It does not read the TC's
PrepareQC. -/
def requestAuthoring (i : AuthoringIn) : Option (Option TcHead) :=
  match i.eligible with
  | none => none
  | some _ =>
    if i.view {authoringZero} 0 then some none else
    match i.highTc with
    | none => none
    | some tc => if authoringNext tc i.view then some (some tc) else none

/-- Observations of one `on_payload_authored(req, body)` call. -/
structure AuthoredIn where
  awaiting : Bool
  /-- `leader_eligible()`. -/
  eligible : Option Me
  /-- `body.admitted_to(&body_budget)`. -/
  admitted : Bool
  /-- `body.source().instance() != self.instance`. -/
  otherInstance : Bool
  /-- `body.source().config() != &self.cfg`. -/
  otherConfig : Bool
  /-- `Build::Requested {{ req, .. }}`. -/
  requested : Option Nat
  req : Nat
  /-- `fresh_build.authoring`: the stored justification, when a fresh build holds a template. -/
  authoring : Option (Option TcHead)
  /-- The template with the body's availability digest differs from the body's header. -/
  otherHeader : Bool
  /-- `template.height`. -/
  templateHeight : UInt64
  /-- `Core.height`. -/
  height : UInt64
  /-- `template.origin_view`. -/
  originView : UInt64
  /-- `Core.view`. -/
  view : UInt64
  /-- The template's epoch, parent hash and parent result differ from the Core's. -/
  otherEpoch : Bool
  otherParent : Bool
  otherResult : Bool
  /-- `fresh_build.admission.take()` is `Some`. -/
  admission : Bool
  /-- The original owner requests a retry before reservation. -/
  deferReservation : Bool
  /-- Deferred authoring wakes at now plus the smaller of the build timeout and payload retry interval, saturating. -/
  retryWake : UInt64
  /-- The authored body. -/
  body : Nat
  /-- The verified contrary slot at reservation time, possibly different since the request. -/
  alternate : Option Exclusion

/-- Exact authored source reaching the pre-reservation check. -/
def authoredCandidate (i : AuthoredIn) : Option (Nat × Option TcHead) :=
  if i.awaiting || i.eligible.isNone || !i.admitted || i.otherInstance || i.otherConfig then none else
  match i.requested with
  | none => none
  | some r =>
    if i.req {reqOp} r then none else
    match i.authoring with
    | none => none
    | some justify =>
      if i.otherHeader || (i.templateHeight {templateHeight} i.height) || (i.originView {originView} i.view) ||
          i.otherEpoch || i.otherParent || i.otherResult then none else
      if !i.admission then none else some (i.body, justify)

/-- Both attachments passed to `propose_block`. A high requires the current
contrary slot to satisfy the same comparison as on receipt. Authentication of
that slot is a separate input from the TC verifier. -/
def authoredAttachments (i : AuthoredIn) : Option (Nat × Option TcHead × Option Exclusion) :=
  if i.deferReservation then none else
  match authoredCandidate i with
  | none => none
  | some (b, none) => some (b, none, none)
  | some (b, some tc) =>
    if tc.high.isSome then
      (i.alternate.filter (permitsFresh tc)).map (fun w => (b, some tc, some w))
    else some (b, some tc, none)

/-- The no-exclusion branch used by the stronger high-following rule. -/
def onPayloadAuthored (i : AuthoredIn) : Option (Nat × Option TcHead) :=
  if i.deferReservation || (i.authoring.join.bind TcHead.high).isSome then none
  else authoredCandidate i

/-- `RecordedProposal`. -/
structure Recorded where
  view : UInt64
  blockHash : Nat
  justify : Option TcHead
  deriving DecidableEq, Repr

/-- Observations of one `propose_block(block, justify)` call. -/
structure BlockIn where
  /-- `leader_eligible()`. -/
  eligible : Option Me
  body : Nat
  justify : Option TcHead
  /-- `AvailableBody::hash(&block, crypto)`. -/
  hash : Nat → Nat
  /-- `Core.view`, read after `put_body`. -/
  view : UInt64
  /-- `Core.safety` is `Some`. -/
  hasRecord : Bool

/-- What `propose_block` passes to `send_proposal`, and the record's new `proposal`. -/
structure BlockOut where
  me : Me
  body : Nat
  justify : Option TcHead
  recorded : Option Recorded
  deriving DecidableEq, Repr

/-- `propose_block`: record the proposal, persist, then `send_proposal(me, block, justify)`. -/
def proposeBlock (i : BlockIn) : Option BlockOut :=
  match i.eligible with
  | none => none
  | some me => some ⟨me, i.body, i.justify, if i.hasRecord then some ⟨i.view, i.hash i.body, i.justify⟩ else none⟩

/-- Observations of one `send_proposal(me, block, justify)` call. -/
structure SendIn where
  body : Nat
  justify : Option TcHead
  /-- `AvailableBody::hash(&block, crypto)`. -/
  hash : Nat → Nat
  /-- The record's signature of an identical recorded proposal (closures 1 and 2). -/
  retained : Option Nat
  /-- The signing route's result: `sign`, `sign_proposal` through `signing_outcome`, or
  none after `request_proposal_admission`. Read only without a retained signature. -/
  fresh : Option Nat
  /-- `Core.view` (the retained filter and the `Proposal`). -/
  view : UInt64
  /-- `Core.proposal` after the broadcast. -/
  held : Option Held

/-- What `send_proposal` sends and accepts. -/
structure SendOut where
  /-- The broadcast `Proposal`'s `(view, justify)` and the block hash. -/
  sent : Option (UInt64 × Option TcHead × Nat)
  /-- `accept_proposal(None, proposal, bh, ad)`: `(proposal.view, proposal.justify, bh)`. -/
  accepts : Option (UInt64 × Option TcHead × Nat)
  deriving DecidableEq, Repr

/-- `send_proposal`: without a signature it returns (`resend_recorded = Some(bh)`);
otherwise it broadcasts the proposal and accepts it when no proposal is held. -/
def sendProposal (i : SendIn) : SendOut :=
  match (match i.retained with | some s => some s | none => i.fresh) with
  | none => ⟨none, none⟩
  | some _ =>
    let p := (i.view, i.justify, i.hash i.body)
    ⟨some p, if {heldOp} i.held then some p else none⟩

/-- Observations of one `resend_recorded_proposal()` call. -/
structure ResendIn where
  /-- `Core.resend_recorded`. -/
  pending : Option Nat
  /-- `Core::signer()`. -/
  signer : Option Me
  /-- The record's `proposal`, if a record exists. -/
  recorded : Option Recorded
  /-- `Core.view`. -/
  view : UInt64
  /-- `blocks.get(&k).cloned()`. -/
  blocks : Nat → Option Nat

/-- `resend_recorded_proposal`: `send_proposal(me, block, recorded.justify)`. -/
def resendRecorded (i : ResendIn) : Option (Me × Nat × Option TcHead) :=
  match i.pending with
  | none => none
  | some bh =>
    match i.signer with
    | none => none
    | some me =>
      match i.recorded.filter (fun r => (r.view {resendView} i.view) && (r.blockHash {resendHash} bh)) with
      | none => none
      | some r =>
        match i.blocks bh with
        | none => none
        | some body => some (me, body, r.justify)

/-! ## Inventories checked against the whole reducer -/

/-- Every write of `Core.high_tc` (statement, aggregate), then each entry of
`on_verified_tc` with its `justify` argument. -/
def highTcWriters : List String := {highTcWriters}

/-- Every call of `send_proposal`, `propose_block`, `accept_proposal`,
`request_authoring`, `request_build`, `resend_recorded_proposal`, `try_repropose` and
`propose`. -/
def callSites : List String := {callSites}

/-- Every write or mutable loan of `Core.fresh_build`, `Core.build`, `Core.safety`,
`FreshBuild.authoring` and `SafetyRecord.proposal`. -/
def stateWriters : List String := {stateWriters}

/-- The `Core` methods and closures run between a decision and `accept_proposal`; none
writes or mutably borrows `Core.view` or `Core.high_tc`. -/
def frame : List String := {frame}

end Sumeragi.CompiledOwnProposalProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, OWN_EXPECTED, "own-proposal path")
    return render(ops, actual)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled own-proposal path matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
