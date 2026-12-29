#!/usr/bin/env python3
"""Compile the reducer's lock rule (`Core::on_qc`) and its callers from the pinned rustc MIR.

The lock `Core.high_pqc` is written in the reducer body only by `on_qc` (strict
increase), `enter_height` (reset at a new height) and `restore_round`
(`clone_from` of the restored record after `record_matches_tip`). This
translator checks

* the complete normal blocks of `votes::on_qc`, its closures and the promoted
  `PqcVia`/`VoteKind` constants it compares against;
* the complete normal blocks of every caller that passes a PrepareQC:
  `timeout::on_timeout` (`PqcVia::Timeout`), `timeout::on_verified_tc`
  (`PqcVia::Tc`), and the callers of `on_verified_tc`: `timeout::on_tc` and
  `proposal::check_justify` with its closure (`try_form_tc` and `try_form_qc`
  are checked by `sumeragi_cert_cache_mir.py`);
* the inventory of every `on_qc` and `on_verified_tc` call site in the reducer
  with the constant `via`/`justify` argument it passes (`on_current` and
  `on_status` pass `PqcVia::Wire`, which `on_qc` verifies itself);
* the inventory of every statement that assigns or mutably borrows
  `Core.high_pqc`, `Core.high_tc` or `Core.proposal`.

The comparisons that decide the lock rule, the per-route guards and the view
tests are read from the MIR and emitted into `CompiledLearnProgram.lean`.
Every other instruction must match its reviewed template: a changed, added,
dropped or reordered statement, block, terminator or call fails with
`Unsupported`. Debug-scope and storage markers are skipped; cleanup blocks and
unwind edges are not interpreted.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported, require  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledLearnProgram.lean"
MACHINE = common.MACHINE

PROGRAMS = {
    "onQc": ("votes.rs", "on_qc", "_1: &mut Core, _2: Qc, _3: PqcVia"),
    "cheapReject": ("votes.rs", "on_qc::{closure#0}", None),
    "inSetB": ("votes.rs", "on_qc::{closure#1}", None),
    "relayClone": ("votes.rs", "on_qc::{closure#2}", None),
    "raises": ("votes.rs", "on_qc::{closure#3}", None),
    "onTimeout": ("timeout.rs", "on_timeout", "_1: &mut Core, _2: TimeoutVote"),
    "staleTimeout": ("timeout.rs", "on_timeout::{closure#0}", None),
    "sameView": ("timeout.rs", "on_timeout::{closure#1}", None),
    "onVerifiedTc": ("timeout.rs", "on_verified_tc", "_1: &mut Core, _2: TimeoutCert, _3: bool"),
    "newerTc": ("timeout.rs", "on_verified_tc::{closure#0}", None),
    "onTc": ("timeout.rs", "on_tc", "_1: &mut Core, _2: TimeoutCert"),
    "staleTc": ("timeout.rs", "on_tc::{closure#0}", None),
    "checkJustify": ("proposal.rs", "check_justify", None),
    "justifyVerify": ("proposal.rs", "check_justify::{closure#0}", None),
}
PROMOTED = {f"onQcConst{i}": ("on_qc", i) for i in range(6)}

OPERATORS = {
    # (program, pattern with one group, name, allowed operators)
    "qcHeight": ("onQc", r"_14 = (Ne|Eq)\(move _15, move _16\)", ("Ne", "Eq")),
    "setBView": ("onQc", r"_36 = (Ge|Gt|Le|Lt)\(copy _27, move _37\)", ("Ge", "Gt", "Le", "Lt")),
    "advanceView": ("onQc", r"_78 = (Gt|Ge|Lt|Le)\(copy _27, move _79\)", ("Gt", "Ge", "Lt", "Le")),
    "currentView": ("onQc", r"_97 = (Eq|Ne)\(copy _27, move _98\)", ("Eq", "Ne")),
    "cheap": ("cheapReject", r"_0 = (Ge|Gt|Le|Lt)\(move _3, move _4\)", ("Ge", "Gt", "Le", "Lt")),
    "raise": ("raises", r"_0 = (Gt|Ge|Lt|Le)\(move _3, move _4\)", ("Gt", "Ge", "Lt", "Le")),
    "timeoutHeight": ("onTimeout", r"_3 = (Ne|Eq)\(move _4, move _5\)", ("Ne", "Eq")),
    "tcHeight": ("onTc", r"_4 = (Ne|Eq)\(move _5, move _6\)", ("Ne", "Eq")),
    "tcStale": ("staleTc", r"_0 = (Ge|Gt|Le|Lt)\(move _3, move _4\)", ("Ge", "Gt", "Le", "Lt")),
    "tcNewer": ("newerTc", r"_0 = (Gt|Ge|Lt|Le)\(move _3, move _4\)", ("Gt", "Ge", "Lt", "Le")),
}


def programs(mir):
    out = {}
    for alias, (file, name, params) in PROGRAMS.items():
        out[alias] = common.program(mir, MACHINE + file, name, params)
    for alias, (owner, index) in PROMOTED.items():
        out[alias] = common.promoted(mir, owner, index)
    return out


def _short(full):
    return re.sub(r"^[\w:]*<impl at ([\w/.]+):\d+:\d+: \d+:\d+>::",
                  lambda m: m[1].rsplit("/", 1)[-1] + "::", full)


def call_sites(mir):
    """Every call of `on_qc` / `on_verified_tc` with the constant it passes as last argument."""
    out = []
    for full, ps, ret, body in common.functions(mir):
        if "::on_qc(" not in body and "::on_verified_tc(" not in body:
            continue
        _, normal, _ = common.parse(ps, body, full)
        for label, rows in normal.items():
            for row in rows:
                m = re.search(r"::(on_qc|on_verified_tc)\(copy _1, (?:copy|move) _\d+, (move _\d+|const \w+)\)", row)
                if not m and re.search(r"::(on_qc|on_verified_tc)\(", row):
                    raise Unsupported(f"justify MIR: unclassified call in {_short(full)}: {row}")
                if not m:
                    continue
                arg = m[2]
                if arg.startswith("move "):
                    local = arg[5:]
                    sources = [r for r in rows if r.startswith(local + " = ")]
                    require(len(sources) == 1, f"{_short(full)} {label}: via of {m[1]}")
                    arg = sources[0].split(" = ", 1)[1].rstrip(";")
                out.append(f"{_short(full)} | {m[1]} | {arg}")
    return out


def _opening(text, end):
    """Index of the parenthesis that text[end - 1] == ')' closes."""
    depth = 0
    for i in range(end - 1, -1, -1):
        depth += {")": 1, "(": -1}.get(text[i], 0)
        if depth == 0:
            return i
    raise Unsupported(f"learn MIR: unbalanced projection in {text}")


def access(row, start):
    """The outermost place around the projection that opens at row[start], and its use.

    The use is `read`, `write`, `borrow` (mutable) or `drop`. A statement that uses the
    place in any other way is unsupported."""
    end = common._balanced(row, start)
    while True:
        if row[:start].endswith("(*") and row.startswith(")", end):
            start, end = start - 2, end + 1
        elif row[:start].endswith("(") and re.match(r"\.\d+: | as (?:variant#)?\w+\)", row[end:]):
            start -= 1
            end = common._balanced(row, start)
        elif index := re.match(r"\[[^\]]*\]", row[end:]):
            end += index.end()
        else:
            break
    before, after = row[:start], row[end:]
    if not before and after.startswith(" = "):
        use = "write"
    elif re.search(r"&(?:raw )?mut $", before):
        use = "borrow"
    elif before == "drop(" and after.startswith(")"):
        use = "drop"
    elif re.search(r"(?:&|\b(?:copy|move) | = discriminant\()$", before):
        use = "read"
    else:
        raise Unsupported(f"learn MIR: unknown use of a protected field: {row}")
    return row[start:end], use


WRITTEN = {"56": "Core.high_pqc", "57": "Core.high_tc", "34": "Core.proposal"}


def writers(mir):
    """Every statement that assigns or mutably borrows the lock, the high TC or the held proposal.

    A read may go through any projection. A write must name the field itself through one
    reference to its owner: a write inside the field, or through a longer path to the
    owner, is unsupported."""
    layout = common.layout(mir, "Core")
    require(layout["high_pqc"] == 56 and layout["high_tc"] == 57 and layout["proposal"] == 34,
            "Core layout of high_pqc/high_tc/proposal")
    field = re.compile(r"\.(56|57|34): std::option::Option<[\w:]+>\)")
    direct = re.compile(r"\(\(\*_\d+\)\.(56|57|34): std::option::Option<[\w:]+>\)")
    out = []
    for full, ps, ret, body in common.functions(mir):
        for line in body.splitlines():
            row = line.strip()
            if row.startswith(("let ", "debug ", "scope ")):
                continue
            places = [access(row, _opening(row, m.end())) for m in field.finditer(row)]
            changed = [place for place, use in places if use != "read"]
            if not changed:
                continue
            require(all(direct.fullmatch(place) for place in changed),
                    f"write through a nested projection in {_short(full)}: {row}")
            row = direct.sub(lambda m: WRITTEN[m[1]], row)
            row = re.sub(r"_\d+", "_", row)
            row = re.sub(r" -> \[return: bb\d+, unwind(?: continue|: bb\d+)\];", ";", row)
            out.append(f"{_short(full)} | {row}")
    return out


def extracted(mir):
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = common.extract(actual[owner], pattern, name, choices)
    actual["calls"] = "\n".join(call_sites(mir))
    actual["writers"] = "\n".join(writers(mir))
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison read from the MIR (OPERATORS).
LEARN_EXPECTED = {
    'onQc': """()
bb0: _122 = const false; _120 = const false; _123 = const false; _121 = const false; _122 = const true; _5 = &Qc.kind; _6 = const machine::votes::<impl machine::Core>::on_qc::promoted[5]; _4 = <VoteKind as PartialEq>::eq(move _5, move _6) => bb1;
bb1: switchInt(move _4) -> [0: bb7, otherwise: bb2];
bb2: _9 = &_3; _10 = const machine::votes::<impl machine::Core>::on_qc::promoted[0]; _8 = <PqcVia as PartialEq>::eq(move _9, move _10) => bb3;
bb3: switchInt(move _8) -> [0: bb5, otherwise: bb4];
bb4: _7 = Via::Formed; goto -> bb6;
bb5: _7 = Via::Qc; goto -> bb6;
bb6: _122 = const false; _11 = move _2; _12 = copy _7; _0 = round::<impl Core>::commit_height(copy _1, move _11, move _12) => bb91;
bb7: _13 = copy Core.awaiting; switchInt(move _13) -> [0: bb8, otherwise: bb80];
bb8: _15 = copy Qc.height; _16 = copy Core.height; _14 = @qcHeight(move _15, move _16); switchInt(move _14) -> [0: bb9, otherwise: bb80];
bb9: _18 = &_3; _19 = const machine::votes::<impl machine::Core>::on_qc::promoted[4]; _17 = <PqcVia as PartialEq>::eq(move _18, move _19) => bb10;
bb10: switchInt(move _17) -> [0: bb16, otherwise: bb11];
bb11: _22 = &Core.high_pqc; _21 = @Option::<Qc>::as_ref(move _22) => bb12;
bb12: _24 = &Qc.view; _23 = {closure on_qc::{closure#0}} { c: move _24 }; _20 = @Option::<&Qc>::is_some_and::<{closure on_qc::{closure#0}}>(move _21, move _23) => bb13;
bb13: switchInt(move _20) -> [0: bb14, otherwise: bb80];
bb14: _26 = &_2; _25 = Core::verify_qc_cached(copy _1, copy _26) => bb15;
bb15: switchInt(move _25) -> [0: bb80, otherwise: bb16];
bb16: _30 = copy Qc.view; _31 = copy Qc.block_hash; _29 = (move _30, move _31); _27 = copy (_29.0: u64); _28 = copy (_29.1: types::Hash32); _33 = &(*_1); _34 = &_2; _32 = Core::signer_keys(move _33, copy _34) => bb17;
bb17: _120 = const true; _37 = copy Core.view; _36 = @setBView(copy _27, move _37); switchInt(move _36) -> [0: bb19, otherwise: bb18];
bb18: _39 = &Core.topo; _38 = Topology::round(move _39, copy _27) => bb20;
bb19: _35 = const false; goto -> bb23;
bb20: _42 = &Qc.signers; _41 = types::Bitmap::ones(move _42) => bb21;
bb21: _40 = &mut _41; _44 = &_38; _43 = {closure on_qc::{closure#1}} { round: move _44 }; _35 = <FlatMap<Enumerate<std::slice::Iter<'_, u8>>, std::iter::Map<Filter<std::ops::Range<u32>, {closure ones::{closure#0}::{closure#0}}>, {closure ones::{closure#0}::{closure#1}}>, {closure ones::{closure#0}}> as Iterator>::any::<{closure on_qc::{closure#1}}>(move _40, move _43) => bb22;
bb22: drop(_38) => bb23;
bb23: _48 = &_3; _49 = const machine::votes::<impl machine::Core>::on_qc::promoted[3]; _47 = <PqcVia as PartialEq>::eq(move _48, move _49) => bb24;
bb24: switchInt(move _47) -> [0: bb26, otherwise: bb25];
bb25: _52 = &(*_1); _51 = Core::my_index(move _52) => bb27;
bb26: _46 = const false; goto -> bb29;
bb27: _50 = &_51; _56 = &(*_1); _55 = Core::proxy_tail_of(move _56, copy _27) => bb28;
bb28: _54 = @Option::<u32>::Some(move _55); _53 = &_54; _46 = <@Option<u32> as PartialEq>::eq(move _50, move _53) => bb92;
bb29: _58 = &_2; _57 = {closure on_qc::{closure#2}} { c: move _58 }; _45 = core::bool::<impl bool>::then::<Qc, {closure on_qc::{closure#2}}>(move _46, move _57) => bb30;
bb30: _121 = const true; _61 = &Core.high_pqc; _60 = @Option::<Qc>::as_ref(move _61) => bb31;
bb31: _63 = &_27; _62 = {closure on_qc::{closure#3}} { view: move _63 }; _59 = @Option::<&Qc>::is_none_or::<{closure on_qc::{closure#3}}>(move _60, move _62) => bb32;
bb32: switchInt(move _59) -> [0: bb37, otherwise: bb33];
bb33: _66 = &_2; _65 = <Qc as Clone>::clone(move _66) => bb34;
bb34: _64 = @Option::<Qc>::Some(move _65); drop(Core.high_pqc) => bb35;
bb35: Core.high_pqc = move _64; _67 = Core::prune_bodies(copy _1) => bb93;
bb37: _71 = &Core.high_pqc; _70 = @Option::<Qc>::as_ref(move _71) => bb38;
bb38: _69 = &_70; _74 = &_2; _73 = @Option::<&Qc>::Some(copy _74); _72 = &_73; _68 = <@Option<&Qc> as PartialEq>::eq(move _69, move _72) => bb39;
bb39: _76 = &_3; _77 = const machine::votes::<impl machine::Core>::on_qc::promoted[2]; _75 = <PqcVia as PartialEq>::ne(move _76, move _77) => bb40;
bb40: switchInt(move _75) -> [0: bb43, otherwise: bb41];
bb41: _79 = copy Core.view; _78 = @advanceView(copy _27, move _79); switchInt(move _78) -> [0: bb43, otherwise: bb42];
bb42: _80 = timeout::<impl Core>::advance_to(copy _1, copy _27, const false) => bb94;
bb43: switchInt(copy _68) -> [0: bb47, otherwise: bb44];
bb44: _82 = &Core.blocks; _83 = &_28; _81 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _82, copy _83) => bb45;
bb45: switchInt(move _81) -> [0: bb46, otherwise: bb47];
bb46: _85 = copy Core.height; _120 = const false; _86 = move _32; _84 = machine::sync::<impl Core>::want(copy _1, copy _28, move _85, move _86) => bb95;
bb47: _88 = &_3; _89 = const machine::votes::<impl machine::Core>::on_qc::promoted[1]; _87 = <PqcVia as PartialEq>::eq(move _88, move _89) => bb48;
bb48: switchInt(move _87) -> [0: bb49, otherwise: bb69];
bb49: _90 = discriminant(_45); switchInt(move _90) -> [1: bb50, 0: bb53, otherwise: bb90];
bb50: _121 = const false; _123 = const true; _91 = move ((_45 as Some).0: message::Qc); _93 = &(*_1); _92 = Core::recipients_of(move _93, copy _27, const false) => bb51;
bb51: _123 = const false; _96 = move _91; _95 = WireMessage::Qc(move _96); _94 = Core::broadcast(copy _1, copy _92, move _95) => bb52;
bb52: _123 = const false; goto -> bb53;
bb53: _98 = copy Core.view; _97 = @currentView(copy _27, move _98); switchInt(move _97) -> [0: bb67, otherwise: bb54];
bb54: _100 = &Core.t_pqc; _99 = @Option::<u64>::is_none(move _100) => bb55;
bb55: switchInt(move _99) -> [0: bb57, otherwise: bb56];
bb56: _102 = copy Core.now; _101 = @Option::<u64>::Some(move _102); Core.t_pqc = move _101; goto -> bb57;
bb57: _105 = const 0_usize; _106 = Lt(copy _105, const 2_usize); assert(move _106, "index out of bounds: the length is {} but the index is {}", const 2_usize, copy _105) success bb58;
bb58: _104 = &mut Core.retx[_105]; _103 = @Option::<Retx>::take(move _104) => bb59;
bb59: _107 = discriminant(_103); switchInt(move _107) -> [1: bb60, 0: bb62, otherwise: bb90];
bb60: _108 = copy ((_103 as Some).0: machine::Retx); _110 = &mut Core.pm; _112 = copy Core.now; _113 = copy (_108.2: u64); _111 = core::num::<impl u64>::saturating_sub(move _112, move _113) => bb61;
bb61: _109 = Pacemaker::record_qc_latency(move _110, move _111) => bb96;
bb62: _114 = copy Core.height; _115 = copy _35; switchInt(move _115) -> [0: bb66, otherwise: bb63];
bb63: _116 = votes::<impl Core>::raise_stage(copy _1, const 1_u8) => bb64;
bb64: _118 = &(*_1); _117 = Core::same_height(move _118, copy _114) => bb65;
bb65: switchInt(move _117) -> [0: bb69, otherwise: bb66];
bb66: _119 = votes::<impl Core>::try_commit(copy _1) => bb97;
bb67: _121 = const false; switchInt(copy _120) -> [0: bb68, otherwise: bb75];
bb68: _120 = const false; drop(_2) => bb72;
bb69: _124 = discriminant(_45); switchInt(move _124) -> [1: bb76, 0: bb70, otherwise: bb90];
bb70: _121 = const false; switchInt(copy _120) -> [0: bb71, otherwise: bb78];
bb71: _120 = const false; goto -> bb80;
bb72: return;
bb75: drop(_32) => bb68;
bb76: switchInt(copy _121) -> [0: bb70, otherwise: bb77];
bb77: drop(((_45 as Some).0: message::Qc)) => bb70;
bb78: drop(_32) => bb71;
bb79: drop(_2) => bb72;
bb80: switchInt(copy _122) -> [0: bb72, otherwise: bb79];
bb90: unreachable;
bb91: goto -> bb80;
bb92: goto -> bb29;
bb93: goto -> bb37;
bb94: goto -> bb43;
bb95: goto -> bb47;
bb96: goto -> bb62;
bb97: goto -> bb67;""",
    'cheapReject': """bool
bb0: _3 = copy Qc.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = @cheap(move _3, move _4); return;""",
    'inSetB': """bool
bb0: _3 = no_retag copy ((*_1).0: &topology::Round); _0 = Round::in_set_b(copy _3, copy _2) => bb1;
bb1: return;""",
    'relayClone': """Qc
bb0: _2 = no_retag copy (_1.0: &message::Qc); _0 = <Qc as Clone>::clone(copy _2) => bb1;
bb1: return;""",
    'raises': """bool
bb0: _5 = no_retag copy (_1.0: &u64); _3 = copy (*_5); _4 = copy Qc.view; _0 = @raise(move _3, move _4); return;""",
    'onTimeout': """()
bb0: _61 = const false; _60 = const false; _61 = const true; _4 = copy TimeoutVote.height; _5 = copy Core.height; _3 = @timeoutHeight(move _4, move _5); switchInt(move _3) -> [0: bb1, otherwise: bb36];
bb1: _9 = &(*_1); _10 = copy TimeoutVote.signer; _8 = Core::timeout_slot(move _9, move _10) => bb2;
bb2: _7 = @Option::<&@Option<TimeoutVote>>::cloned(move _8) => bb3;
bb3: _11 = discriminant(_7); switchInt(move _11) -> [1: bb4, 0: bb36, otherwise: bb41];
bb4: _60 = const true; _6 = move ((_7 as Some).0: @Option<message::TimeoutVote>); _14 = &_6; _13 = @Option::<TimeoutVote>::as_ref(move _14) => bb5;
bb5: _16 = &_2; _15 = {closure on_timeout::{closure#0}} { t: move _16 }; _12 = @Option::<&TimeoutVote>::is_some_and::<{closure on_timeout::{closure#0}}>(move _13, move _15) => bb6;
bb6: switchInt(move _12) -> [0: bb7, otherwise: bb34];
bb7: _22 = &(*_1); _23 = &Core.cfg; _21 = Core::verifier(move _22, copy _23) => bb8;
bb8: _20 = &_21; _24 = &_2; _19 = Verifier::<'_>::verify_timeout_signature(move _20, copy _24) => bb9;
bb9: _18 = &_19; _17 = std::result::Result::<(), CertError>::is_err(move _18) => bb10;
bb10: switchInt(move _17) -> [0: bb11, otherwise: bb34];
bb11: _25 = &TimeoutVote.high_pqc; _26 = discriminant((*_25)); switchInt(move _26) -> [1: bb12, 0: bb17, otherwise: bb41];
bb12: _27 = &(((*_25) as Some).0: message::Qc); _31 = &Core.high_pqc; _30 = @Option::<Qc>::as_ref(move _31) => bb13;
bb13: _29 = &_30; _33 = @Option::<&Qc>::Some(copy _27); _32 = &_33; _28 = <@Option<&Qc> as PartialEq>::ne(move _29, move _32) => bb14;
bb14: switchInt(move _28) -> [0: bb17, otherwise: bb15];
bb15: _34 = Core::verify_qc_cached(copy _1, copy _27) => bb16;
bb16: switchInt(move _34) -> [0: bb34, otherwise: bb17];
bb17: _60 = const false; _36 = move _6; _38 = &TimeoutVote.view; _37 = {closure on_timeout::{closure#1}} { t: move _38 }; _35 = @Option::<TimeoutVote>::filter::<{closure on_timeout::{closure#1}}>(move _36, move _37) => bb18;
bb18: _39 = discriminant(_35); switchInt(move _39) -> [1: bb19, 0: bb22, otherwise: bb41];
bb19: _40 = move ((_35 as Some).0: message::TimeoutVote); _43 = copy TimeoutVote.view; _44 = copy TimeoutVote.signer; _42 = EvKey::Timeout(move _43, move _44); _46 = Box::<TimeoutVote>::new(copy _40) => bb20;
bb20: _61 = const false; _48 = move _2; _47 = Box::<TimeoutVote>::new(move _48) => bb21;
bb21: _45 = Evidence::TimeoutEquivocation(move _46, move _47); _41 = Core::report(copy _1, move _42, move _45) => bb42;
bb22: _49 = copy Core.height; _51 = &TimeoutVote.high_pqc; _50 = <@Option<Qc> as Clone>::clone(move _51) => bb23;
bb23: _52 = discriminant(_50); switchInt(move _52) -> [1: bb24, 0: bb27, otherwise: bb41];
bb24: _53 = move ((_50 as Some).0: message::Qc); _55 = PqcVia::Timeout; _54 = votes::<impl Core>::on_qc(copy _1, copy _53, move _55) => bb25;
bb25: _57 = &(*_1); _56 = Core::same_height(move _57, copy _49) => bb26;
bb26: switchInt(move _56) -> [0: bb34, otherwise: bb27];
bb27: _61 = const false; _59 = move _2; _58 = timeout::<impl Core>::timeout_insert(copy _1, move _59) => bb28;
bb28: _60 = const false; goto -> bb30;
bb29: _60 = const false; goto -> bb36;
bb30: return;
bb33: drop(_6) => bb29;
bb34: switchInt(copy _60) -> [0: bb29, otherwise: bb33];
bb35: drop(_2) => bb30;
bb36: switchInt(copy _61) -> [0: bb30, otherwise: bb35];
bb41: unreachable;
bb42: goto -> bb34;""",
    'staleTimeout': """bool
bb0: _4 = copy TimeoutVote.view; _13 = no_retag copy (_1.0: &message::TimeoutVote); _5 = copy TimeoutVote.view; _3 = Gt(move _4, move _5); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _0 = const true; goto -> bb7;
bb2: _7 = copy TimeoutVote.view; _14 = no_retag copy (_1.0: &message::TimeoutVote); _8 = copy TimeoutVote.view; _6 = Eq(move _7, move _8); switchInt(move _6) -> [0: bb4, otherwise: bb3];
bb3: _10 = TimeoutVote::hq(copy _2) => bb5;
bb4: _0 = const false; goto -> bb7;
bb5: _9 = &_10; _15 = no_retag copy (_1.0: &message::TimeoutVote); _12 = TimeoutVote::hq(copy _15) => bb6;
bb6: _11 = &_12; _0 = <@Option<u64> as PartialEq>::eq(move _9, move _11) => bb7;
bb7: return;""",
    'sameView': """bool
bb0: _3 = copy TimeoutVote.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = Eq(move _3, move _4); return;""",
    'onVerifiedTc': """()
bb0: _66 = const false; _64 = const false; _67 = const false; _65 = const false; _66 = const true; _6 = copy TimeoutCert.view; _5 = core::num::<impl u64>::checked_add(move _6, const 1_u64) => bb1;
bb1: _7 = discriminant(_5); switchInt(move _7) -> [1: bb2, 0: bb3, otherwise: bb61];
bb2: _4 = copy ((_5 as Some).0: u64); _10 = &Core.high_tc; _9 = @Option::<TimeoutCert>::as_ref(move _10) => bb4;
bb3: drop(_2) => bb46;
bb4: _12 = &TimeoutCert.view; _11 = {closure on_verified_tc::{closure#0}} { tc: move _12 }; _8 = @Option::<&TimeoutCert>::is_none_or::<{closure on_verified_tc::{closure#0}}>(move _9, move _11) => bb5;
bb5: switchInt(move _8) -> [0: bb28, otherwise: bb6];
bb6: _14 = &mut Core.high_tc; _16 = &_2; _15 = <TimeoutCert as Clone>::clone(move _16) => bb7;
bb7: _13 = @Option::<TimeoutCert>::replace(move _14, move _15) => bb8;
bb8: _65 = const true; _18 = &TimeoutCert.high_pqc; _17 = @Option::<Qc>::is_none(move _18) => bb9;
bb9: switchInt(move _17) -> [0: bb13, otherwise: bb10];
bb10: _19 = @Option::<Box<TimeoutCert>>::None; drop(Core.alternate_tc) => bb11;
bb11: Core.alternate_tc = move _19; goto -> bb26;
bb13: _20 = discriminant(_13); switchInt(move _20) -> [1: bb14, 0: bb26, otherwise: bb61];
bb14: _65 = const false; _64 = const true; _21 = move ((_13 as Some).0: message::TimeoutCert); _26 = &TimeoutCert.high_pqc; _25 = @Option::<Qc>::as_ref(move _26) => bb15;
bb15: _24 = @Option::<&Qc>::map::<Hash32, {closure on_verified_tc::{closure#1}}>(move _25, const ZeroSized: {closure on_verified_tc::{closure#1}}) => bb16;
bb16: _23 = &_24; _30 = &TimeoutCert.high_pqc; _29 = @Option::<Qc>::as_ref(move _30) => bb17;
bb17: _28 = @Option::<&Qc>::map::<Hash32, {closure on_verified_tc::{closure#2}}>(move _29, const ZeroSized: {closure on_verified_tc::{closure#2}}) => bb18;
bb18: _27 = &_28; _22 = <@Option<Hash32> as PartialEq>::ne(move _23, move _27) => bb19;
bb19: switchInt(move _22) -> [0: bb24, otherwise: bb20];
bb20: _64 = const false; _33 = move _21; _32 = Box::<TimeoutCert>::new(move _33) => bb21;
bb21: _31 = @Option::<Box<TimeoutCert>>::Some(move _32); drop(Core.alternate_tc) => bb22;
bb22: Core.alternate_tc = move _31; goto -> bb24;
bb24: switchInt(copy _64) -> [0: bb25, otherwise: bb48];
bb25: _64 = const false; goto -> bb26;
bb26: _68 = discriminant(_13); switchInt(move _68) -> [1: bb49, 0: bb27, otherwise: bb61];
bb27: _65 = const false; goto -> bb29;
bb28: _35 = &_2; _34 = timeout::<impl Core>::remember_alternate(copy _1, copy _35) => bb62;
bb29: _37 = &TimeoutCert.high_pqc; _36 = <@Option<Qc> as Clone>::clone(move _37) => bb30;
bb30: _38 = discriminant(_36); switchInt(move _38) -> [1: bb31, 0: bb32, otherwise: bb61];
bb31: _39 = move ((_36 as Some).0: message::Qc); _41 = PqcVia::Tc; _40 = votes::<impl Core>::on_qc(copy _1, copy _39, move _41) => bb63;
bb32: _43 = copy TimeoutCert.view; _44 = copy Core.view; _42 = Ge(move _43, move _44); switchInt(move _42) -> [0: bb45, otherwise: bb33];
bb33: _45 = copy Core.awaiting; switchInt(move _45) -> [0: bb34, otherwise: bb45];
bb34: _47 = &Core.topo; _46 = Topology::leader(move _47, copy _4) => bb35;
bb35: _50 = @Option::<u32>::Some(copy _46); _49 = &_50; _53 = &(*_1); _52 = Core::my_index(move _53) => bb36;
bb36: _51 = &_52; _48 = <@Option<u32> as PartialEq>::ne(move _49, move _51) => bb37;
bb37: switchInt(move _48) -> [0: bb44, otherwise: bb38];
bb38: switchInt(copy _3) -> [0: bb39, otherwise: bb44];
bb39: _55 = &(*_1); _54 = Core::member_key(move _55, copy _46) => bb40;
bb40: _56 = discriminant(_54); switchInt(move _56) -> [1: bb41, 0: bb44, otherwise: bb61];
bb41: _57 = move ((_54 as Some).0: types::PublicKey); _67 = const true; _59 = move _57; _66 = const false; _62 = move _2; _61 = Box::<TimeoutCert>::new(move _62) => bb42;
bb42: _60 = WireMessage::Tc(move _61); _67 = const false; _58 = Core::send(copy _1, move _59, move _60) => bb43;
bb43: _67 = const false; goto -> bb44;
bb44: _63 = timeout::<impl Core>::advance_to(copy _1, copy _4, const true) => bb64;
bb45: switchInt(copy _66) -> [0: bb46, otherwise: bb51];
bb46: return;
bb48: drop(_21) => bb25;
bb49: switchInt(copy _65) -> [0: bb27, otherwise: bb50];
bb50: drop(((_13 as Some).0: message::TimeoutCert)) => bb27;
bb51: drop(_2) => bb46;
bb61: unreachable;
bb62: goto -> bb29;
bb63: goto -> bb32;
bb64: goto -> bb45;""",
    'newerTc': """bool
bb0: _5 = no_retag copy (_1.0: &u64); _3 = copy (*_5); _4 = copy TimeoutCert.view; _0 = @tcNewer(move _3, move _4); return;""",
    'onTc': """()
bb0: _29 = const false; _29 = const true; _3 = copy Core.awaiting; switchInt(move _3) -> [0: bb1, otherwise: bb17];
bb1: _5 = copy TimeoutCert.height; _6 = copy Core.height; _4 = @tcHeight(move _5, move _6); switchInt(move _4) -> [0: bb2, otherwise: bb17];
bb2: _9 = &Core.high_tc; _8 = @Option::<TimeoutCert>::as_ref(move _9) => bb3;
bb3: _11 = &TimeoutCert.view; _10 = {closure on_tc::{closure#0}} { tc: move _11 }; _7 = @Option::<&TimeoutCert>::is_some_and::<{closure on_tc::{closure#0}}>(move _8, move _10) => bb4;
bb4: switchInt(move _7) -> [0: bb12, otherwise: bb5];
bb5: _13 = &(*_1); _14 = &_2; _12 = timeout::<impl Core>::useful_alternate(move _13, copy _14) => bb6;
bb6: switchInt(move _12) -> [0: bb17, otherwise: bb7];
bb7: _16 = &TimeoutCert.instance; _17 = &Core.instance; _15 = <Hash32 as PartialEq>::eq(move _16, move _17) => bb8;
bb8: switchInt(move _15) -> [0: bb17, otherwise: bb9];
bb9: _19 = &_2; _18 = Core::verify_tc_cached(copy _1, copy _19) => bb10;
bb10: switchInt(move _18) -> [0: bb17, otherwise: bb11];
bb11: _21 = &_2; _20 = timeout::<impl Core>::remember_alternate(copy _1, copy _21) => bb22;
bb12: _23 = &TimeoutCert.instance; _24 = &Core.instance; _22 = <Hash32 as PartialEq>::ne(move _23, move _24) => bb13;
bb13: switchInt(move _22) -> [0: bb14, otherwise: bb17];
bb14: _26 = &_2; _25 = Core::verify_tc_cached(copy _1, copy _26) => bb15;
bb15: switchInt(move _25) -> [0: bb17, otherwise: bb16];
bb16: _29 = const false; _28 = move _2; _27 = timeout::<impl Core>::on_verified_tc(copy _1, move _28, const false) => bb23;
bb17: drop(_2) => bb18;
bb18: return;
bb22: goto -> bb17;
bb23: goto -> bb18;""",
    'staleTc': """bool
bb0: _3 = copy TimeoutCert.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = @tcStale(move _3, move _4); return;""",
    'checkJustify': """@Option<Defect>
bb0: _3 = copy Core.height; _4 = {closure check_justify::{closure#0}} { self: copy _1 }; _0 = message::Proposal::justify_defect::<{closure check_justify::{closure#0}}>(copy _2, move _3, move _4) => bb1;
bb1: _6 = &_0; _5 = @Option::<Defect>::is_none(move _6) => bb2;
bb2: switchInt(move _5) -> [0: bb10, otherwise: bb3];
bb3: _7 = &Proposal.justify; _8 = discriminant((*_7)); switchInt(move _8) -> [1: bb4, 0: bb10, otherwise: bb11];
bb4: _9 = &(((*_7) as Some).0: message::TimeoutCert); _11 = <TimeoutCert as Clone>::clone(copy _9) => bb5;
bb5: _10 = timeout::<impl Core>::on_verified_tc(copy _1, move _11, const true) => bb6;
bb6: _13 = copy Core.height; _14 = copy Proposal.height; _12 = Eq(move _13, move _14); switchInt(move _12) -> [0: bb10, otherwise: bb7];
bb7: _16 = &Proposal.exclusion; _15 = @Option::<Box<TimeoutCert>>::as_deref(move _16) => bb8;
bb8: _17 = discriminant(_15); switchInt(move _17) -> [1: bb9, 0: bb10, otherwise: bb11];
bb9: _18 = copy ((_15 as Some).0: &message::TimeoutCert); _19 = timeout::<impl Core>::remember_alternate(copy _1, copy _18) => bb10;
bb10: return;
bb11: unreachable;""",
    'justifyVerify': """bool
bb0: _4 = &TimeoutCert.instance; _6 = no_retag copy ((*_1).0: &mut machine::Core); _5 = &Core.instance; _3 = <Hash32 as PartialEq>::eq(move _4, move _5) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _7 = no_retag copy ((*_1).0: &mut machine::Core); _0 = Core::verify_tc_cached(copy _7, copy _2) => bb4;
bb3: _0 = const false; goto -> bb4;
bb4: return;""",
    'onQcConst0': """&PqcVia: _1 = PqcVia::Formed; _0 = &_1; return;""",
    'onQcConst1': """&PqcVia: _1 = PqcVia::Tc; _0 = &_1; return;""",
    'onQcConst2': """&PqcVia: _1 = PqcVia::Tc; _0 = &_1; return;""",
    'onQcConst3': """&PqcVia: _1 = PqcVia::Formed; _0 = &_1; return;""",
    'onQcConst4': """&PqcVia: _1 = PqcVia::Wire; _0 = &_1; return;""",
    'onQcConst5': """&VoteKind: _1 = VoteKind::Commit; _0 = &_1; return;""",
    'calls': """intake.rs::on_current | on_qc | PqcVia::Wire
intake.rs::on_status | on_qc | PqcVia::Wire
proposal.rs::check_justify | on_verified_tc | const true
timeout.rs::on_timeout | on_qc | PqcVia::Timeout
timeout.rs::try_form_tc | on_verified_tc | const false
timeout.rs::on_tc | on_verified_tc | const false
timeout.rs::on_verified_tc | on_qc | PqcVia::Tc
votes.rs::try_form_qc | on_qc | PqcVia::Formed""",
    'writers': """proposal.rs::accept_proposal | drop(Core.proposal);
proposal.rs::accept_proposal | Core.proposal = move _;
proposal.rs::accept_proposal | Core.proposal = move _;
restart.rs::restore_round | _ = &mut Core.high_pqc;
restart.rs::restore_round | _ = &mut Core.high_tc;
round.rs::enter_height | drop(Core.proposal);
round.rs::enter_height | Core.proposal = move _;
round.rs::enter_height | Core.proposal = move _;
round.rs::enter_height | drop(Core.high_pqc);
round.rs::enter_height | Core.high_pqc = move _;
round.rs::enter_height | drop(Core.high_tc);
round.rs::enter_height | Core.high_pqc = move _;
round.rs::enter_height | Core.high_tc = move _;
round.rs::enter_height | Core.high_tc = move _;
timeout.rs::on_verified_tc | _ = &mut Core.high_tc;
timeout.rs::advance_to | drop(Core.proposal);
timeout.rs::advance_to | Core.proposal = move _;
timeout.rs::advance_to | Core.proposal = move _;
votes.rs::on_qc | drop(Core.high_pqc);
votes.rs::on_qc | Core.high_pqc = move _;
votes.rs::on_qc | Core.high_pqc = move _;""",
}


LEAN_OPS = common.LEAN_OPS


def render(ops):
    o = {name: LEAN_OPS[op] for name, op in ops.items()}
    return LEAN_TEMPLATE.format(**o)


LEAN_TEMPLATE = """-- Generated by scripts/formal/sumeragi_learn_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.VotePool

/-! # Compiled lock rule

The normal-return projection of the reviewed MIR of `Core::on_qc`
(`machine/votes.rs`) and of the callers that pass it a PrepareQC:
`on_timeout` (`PqcVia::Timeout`), `on_verified_tc` (`PqcVia::Tc`) and the
guard of `on_tc`, which enters `on_verified_tc` after `verify_tc_cached`.
`on_current` and `on_status` pass `PqcVia::Wire`, and `try_form_qc` passes
`PqcVia::Formed` (`sumeragi_cert_cache_mir.py` checks that body).

A certificate is a `VotePool.QC`; `PartialEq` on `Qc` is equality. Results of
calls are observations: `verify_qc_cached`, `verify_timeout_signature`,
`verify_tc_cached`, the set-B and proxy-tail lookups, `blocks.contains_key`,
`retx[0].take()`, `same_height`, and `Core.view` where it is read again after
a call that may change it. `Call` lists, in order, the calls with a mutable
`Core` receiver. The lock is written in this body only at the strict-increase
store; the reviewed writer inventory adds `enter_height` (reset) and
`restore_round` (`clone_from`).

Read from the MIR: the height guard `{qcHeight}`, the wire cheap reject
`{cheap}`, the strict increase `{raise}`, the set-B view test `{setBView}`, the
advance test `{advanceView}`, the current-view test `{currentView}`, the
timeout height guard `{timeoutHeight}`, the TC height guard `{tcHeight}`, the
stale-TC test `{tcStale}` and the newer-TC test `{tcNewer}`. -/
namespace Sumeragi.CompiledLearnProgram

open VotePool (QC Kind)

/-- `PqcVia`. -/
inductive Via where
  | wire
  | timeout
  | tc
  | formed
  deriving DecidableEq, Repr

/-- Observations of one `on_qc(qc, via)` call. -/
structure QcIn where
  via : Via
  qc : QC
  awaiting : Bool
  height : UInt64
  /-- `Core.high_pqc` at entry. -/
  lock : Option QC
  /-- `verify_qc_cached(&qc)`, read on the wire route after the cheap reject. -/
  verified : Bool
  /-- `Core.view` at the set-B test. -/
  viewB : UInt64
  /-- Some signer of `qc` is in set B of `round(qc.view)`. -/
  setB : Bool
  /-- `my_index() == Some(proxy_tail_of(qc.view))`, read on the formed route. -/
  relay : Bool
  /-- `high_pqc.as_ref() == Some(&qc)` after the store and `prune_bodies`. -/
  armed : Bool
  /-- `Core.view` at the advance test. -/
  viewA : UInt64
  /-- `blocks.contains_key(&qc.block_hash)`. -/
  hasBody : Bool
  /-- `Core.view` at the current-view test (after `advance_to`, `want`, `broadcast`). -/
  viewC : UInt64
  /-- `retx[0].take()` is `Some`. -/
  latency : Bool
  /-- `same_height(h0)` after `raise_stage(1)`. -/
  same : Bool
  deriving DecidableEq, Repr

/-- Calls with a mutable `Core` receiver, in order. -/
inductive Call where
  | commitHeight (formed : Bool)
  | verify
  | prune
  | advance (view : UInt64)
  | want
  | broadcast
  | latency
  | raiseStage
  | tryCommit
  deriving DecidableEq, Repr

structure QcOut where
  lock : Option QC
  calls : List Call
  deriving DecidableEq, Repr

/-- The guards before the lock step. `some calls`: an early return after `calls`. -/
def onQcGuard (i : QcIn) : Option (List Call) :=
  if i.qc.fields.kind == .commit then some [.commitHeight (i.via == .formed)] else
  if i.awaiting then some [] else
  if i.qc.fields.height {qcHeight} i.height then some [] else
  if i.via == .wire && i.lock.any (fun c => decide (c.fields.view {cheap} i.qc.fields.view)) then some [] else
  if i.via == .wire && !i.verified then some [.verify] else none

/-- `high_pqc.as_ref().is_none_or(|q| *view {raise} q.view)`. -/
def raises (i : QcIn) : Bool := i.lock.all (fun c => decide (i.qc.fields.view {raise} c.fields.view))

/-- `high_pqc` after the body of `on_qc` (before any callee runs). -/
def onQcLock (i : QcIn) : Option QC :=
  match onQcGuard i with
  | some _ => i.lock
  | none => if raises i then some i.qc else i.lock

/-- Calls from the guards to the TC-route return: verification, the store's
`prune_bodies`, `advance_to(qc.view, false)` and `want`. -/
def lockCalls (i : QcIn) : List Call :=
  let w := i.qc.fields.view
  let c₀ : List Call := if i.via == .wire then [.verify] else []
  let c₁ := c₀ ++ (if raises i then [.prune] else [])
  let c₂ := c₁ ++ (if i.via != .tc && decide (w {advanceView} i.viewA) then [.advance w] else [])
  c₂ ++ (if i.armed && !i.hasBody then [.want] else [])

/-- Calls after the TC-route return: the proxy-tail relay, latency, `raise_stage(1)` and
`try_commit`. -/
def tailCalls (i : QcIn) : List Call :=
  let w := i.qc.fields.view
  let setB := decide (w {setBView} i.viewB) && i.setB
  let relay := i.via == .formed && i.relay
  let c₄ : List Call := if relay then [.broadcast] else []
  if !decide (w {currentView} i.viewC) then c₄ else
  let c₅ := c₄ ++ (if i.latency then [.latency] else [])
  if setB then
    if i.same then c₅ ++ [.raiseStage, .tryCommit] else c₅ ++ [.raiseStage]
  else c₅ ++ [.tryCommit]

def onQcCalls (i : QcIn) : List Call :=
  match onQcGuard i with
  | some calls => calls
  | none => lockCalls i ++ (if i.via == .tc then [] else tailCalls i)

/-- `on_qc` for a certificate of either kind. -/
def onQc (i : QcIn) : QcOut := ⟨onQcLock i, onQcCalls i⟩

/-- Observations of one `on_timeout(t)` call up to its `on_qc` call. -/
structure TimeoutIn where
  height : UInt64
  coreHeight : UInt64
  /-- `timeout_slot(t.signer).cloned()` is `Some(old)`. -/
  slot : Bool
  /-- The cheap reject on `old`. -/
  stale : Bool
  /-- `verify_timeout_signature(&t).is_ok()`. -/
  signed : Bool
  /-- `t.high_pqc`. -/
  high : Option QC
  /-- `Core.high_pqc` at the carried-QC check. -/
  lock : Option QC
  /-- `verify_qc_cached(qc)`, read only when `high_pqc != Some(qc)`. -/
  verified : Bool
  /-- `old.filter(|o| o.view == t.view)` is `Some` (equivocation report, return). -/
  equivocation : Bool
  deriving DecidableEq, Repr

/-- The certificate `on_timeout` passes to `on_qc(qc, PqcVia::Timeout)`, if any. Between the
lock read and the call the body writes no `Core` field (`verify_qc_cached` writes only the
certificate cache), so `on_qc` sees the same lock. -/
def timeoutQc (i : TimeoutIn) : Option QC :=
  if i.height {timeoutHeight} i.coreHeight then none else
  if !i.slot then none else
  if i.stale then none else
  if !i.signed then none else
  match i.high with
  | none => none
  | some q =>
    if i.lock != some q && !i.verified then none else
    if i.equivocation then none else some q

/-- Observations of one `on_tc(tc)` call. -/
structure TcIn where
  awaiting : Bool
  tcHeight : UInt64
  height : UInt64
  /-- `Core.high_tc` mapped to its view. -/
  highTc : Option UInt64
  tcView : UInt64
  /-- `tc.instance == self.instance`. -/
  instanceOk : Bool
  /-- `verify_tc_cached(&tc)`, read after the other guards. -/
  verified : Bool
  deriving DecidableEq, Repr

/-- `on_tc` calls `on_verified_tc(tc, false)`. -/
def onTcEnters (i : TcIn) : Bool :=
  if i.awaiting then false else
  if i.tcHeight {tcHeight} i.height then false else
  if i.highTc.any (fun x => decide (x {tcStale} i.tcView)) then false else
  if !i.instanceOk then false else i.verified

/-- `on_verified_tc` replaces `Core.high_tc` with the TC. -/
def newerTc (highTc : Option UInt64) (tcView : UInt64) : Bool :=
  highTc.all (fun x => decide (tcView {tcNewer} x))

end Sumeragi.CompiledLearnProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, LEARN_EXPECTED, "lock rule")
    return render(ops)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled lock rule matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
