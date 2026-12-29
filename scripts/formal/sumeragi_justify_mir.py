#!/usr/bin/env python3
"""Compile the reducer's view-change justification rule from the pinned rustc MIR.

A Prepare vote is cast by `try_prepare` for the held proposal `Core.proposal`,
which only `accept_proposal` sets to `Some` (writer inventory in
`sumeragi_learn_mir.py`). This translator checks the complete normal blocks of

* `proposal::on_proposal` and its `check_header` closure, which reach
  `accept_proposal(Some(from), p, bh, ad)` only after `check_justify(&p)` and
  `check_parent(&p).or_else(|| check_header(&p, bh))` returned `None`;
* `proposal::check_justify` and its verification closure
  (`tc.instance == self.instance && self.verify_tc_cached(tc)`), and
  `message::Proposal::justify_defect`, its exclusion closure, `TimeoutCert::permits_fresh_with`
  with both closures, `Proposal::required_high` and its exclusion filter, and the
  arguments `Proposal::att_digest` passes to the digest function;
* `proposal::check_header`, its `enabled` closure, `message::Proposal::header_defect`
  and its TC-rule closures, and the constant `NO_TC_RULE`;
* `proposal::accept_proposal` and its closures (the stored `Held.expected`), and
  `proposal::certified_results` with its closures (what `try_prepare` compares
  the execution result with),

against reviewed templates. The comparisons and constants that decide the rule
are read from the MIR and emitted into `CompiledJustifyProgram.lean`; every
other instruction must match exactly or the translator fails with `Unsupported`.
Debug-scope and storage markers are skipped; cleanup blocks and unwind edges
are not interpreted.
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
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledJustifyProgram.lean"
MACHINE = common.MACHINE
MESSAGE = "crates/iroha_sumeragi/src/message.rs"

PROGRAMS = {
    "onProposal": (MACHINE + "proposal.rs", "on_proposal", None),
    "headerCall": (MACHINE + "proposal.rs", "on_proposal::{closure#2}", None),
    "checkJustify": (MACHINE + "proposal.rs", "check_justify", None),
    "justifyVerify": (MACHINE + "proposal.rs", "check_justify::{closure#0}", None),
    "justifyDefect": (
        MESSAGE, "justify_defect",
        "_1: &message::Proposal, _2: u64, _3: impl FnMut(&TimeoutCert) -> bool",
    ),
    "justifyWitness": (MESSAGE, "justify_defect::{closure#0}", None),
    "permits": (MESSAGE, "permits_fresh_with", "_1: &TimeoutCert, _2: &TimeoutCert"),
    "permitsHigh": (MESSAGE, "permits_fresh_with::{closure#0}", None),
    "permitsDifferent": (MESSAGE, "permits_fresh_with::{closure#0}::{closure#0}", None),
    "requiredHigh": (MESSAGE, "required_high", "_1: &message::Proposal"),
    "requiredFilter": (MESSAGE, "required_high::{closure#0}", None),
    "attachments": (MESSAGE, "att_digest", "_1: &message::Proposal, _2: &dyn crypto::Crypto"),
    "checkHeader": (MACHINE + "proposal.rs", "check_header", None),
    "enabled": (MACHINE + "proposal.rs", "check_header::{closure#0}", None),
    "headerDefect": (
        MESSAGE, "header_defect",
        "_1: &message::Proposal, _2: Hash32, _3: u64, _4: (Hash32, Hash32), "
        "_5: &HeightConfig, _6: &Topology, _7: Hash32, _8: impl Fn(Defect) -> bool",
    ),
    "headerFilter": (MESSAGE, "header_defect::{closure#1}", None),
    "accept": (MACHINE + "proposal.rs", "accept_proposal", None),
    "acceptFilter": (MACHINE + "proposal.rs", "accept_proposal::{closure#0}", None),
    "acceptField": (MACHINE + "proposal.rs", "accept_proposal::{closure#1}", None),
    "certified": (MACHINE + "proposal.rs", "certified_results", None),
    "certifiedHeld": (MACHINE + "proposal.rs", "certified_results::{closure#0}", None),
    "certifiedLock": (MACHINE + "proposal.rs", "certified_results::{closure#1}", None),
}

OPERATORS = {
    # (program, pattern with one group, name, allowed values or None for a decimal literal)
    "justifyHeight": ("justifyDefect", r"_17 = (Ne|Eq)\(move _18, copy _2\)", ("Ne", "Eq")),
    "justifyView": ("justifyDefect", r"_19 = <@Option<u64> as PartialEq>::(ne|eq)\(move _20, move _23\)", ("ne", "eq")),
    "justifyOffset": ("justifyDefect", r"checked_sub\(copy _14, const (\d+)_u64\)", None),
    "upper": ("permits", r"_12 = (Le|Lt|Ge|Gt)\(move _13, move _14\)", ("Le", "Lt", "Ge", "Gt")),
    "lower": ("permitsHigh", r"_3 = (Le|Lt|Ge|Gt)\(move _4, move _5\)", ("Le", "Lt", "Ge", "Gt")),
    "other": ("permitsDifferent", r"_0 = <Hash32 as PartialEq>::(ne|eq)\(move _3, move _4\)", ("ne", "eq")),
    "tcRule": ("headerDefect", r"_59 = <Hash32 as PartialEq>::(ne|eq)\(move _60, move _61\)", ("ne", "eq")),
    "tcRuleView": ("headerFilter", r"_3 = (Gt|Ge|Ne)\(move _4, const 0_u64\)", ("Gt", "Ge", "Ne")),
    "acceptView": ("acceptFilter", r"_3 = (Gt|Ge|Ne)\(move _4, const 0_u64\)", ("Gt", "Ge", "Ne")),
    "expectedField": ("acceptField", r"_0 = copy Qc\.(result|block_hash);", ("result", "block_hash")),
    "heldField": ("certifiedHeld", r"_3 = &machine::Held\.(bh|ad);", ("bh", "ad")),
    "lockField": ("certifiedLock", r"_3 = &Qc\.(block_hash|result);", ("block_hash", "result")),
    "lockResult": ("certified", r"_23 = copy Qc\.(result|block_hash);", ("result", "block_hash")),
    "behind": ("onProposal", r"_56 = (Lt|Le)\(copy _5, move _57\)", ("Lt", "Le")),
    "ahead": ("onProposal", r"_66 = (Gt|Ge)\(copy _5, move _67\)", ("Gt", "Ge")),
    "tcRuleDefect": ("enabled", r"switchInt\(move _3\) -> \[9: bb4, 10: bb4, (\d+): bb2, 16: bb3", None),
}


def no_tc_rule(mir):
    hits = re.findall(r"^const NO_TC_RULE: bool = const (true|false);$", mir, re.M)
    require(len(hits) == 1, "NO_TC_RULE")
    return hits[0]


def operand_fields(mir, typ, raw):
    """Keep the local name on each side of a witness comparison."""
    layout = common.layout(mir, typ)
    require(layout, f"field layout of {typ}")
    fields = {n: field for field, n in layout.items()}
    types = {"instance": "types::Hash32", "epoch": "types::EpochId", "height": "u64", "view": "u64",
             "high_pqc": "@Option<message::Qc>", "block_hash": "types::Hash32"}

    def replace(m):
        field = fields.get(int(m[2]))
        require(types.get(field) == m[3], f"unexpected witness field in {typ}: {m[0]}")
        return f"{m[1]}.{field}"

    return re.sub(r"\(\(\*(_\d+)\)\.(\d+): ([^()]+)\)", replace, raw)


def programs(mir):
    out = {}
    for alias, (path, name, params) in PROGRAMS.items():
        # Aliasing both operands to the same field name would erase the
        # orientation of the witness bound, or permit a self-comparison.
        if alias in ("permits", "permitsDifferent"):
            typ = "TimeoutCert" if alias == "permits" else "Qc"
            raw = common.program(mir, path, name, params, structs=())
            out[alias] = operand_fields(mir, typ, raw)
        else:
            out[alias] = common.program(mir, path, name, params)
    return out


def extract(text, pattern, what, choices):
    if choices is not None:
        return common.extract(text, pattern, what, choices)
    hits = list(re.finditer(pattern, text))
    require(len(hits) == 1, f"literal site {what}")
    return text[:hits[0].start(1)] + "@" + what + text[hits[0].end(1):], hits[0][1]


def extracted(mir):
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = extract(actual[owner], pattern, name, choices)
    ops["noTcRule"] = no_tc_rule(mir)
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison or constant read from the MIR (OPERATORS).
JUSTIFY_EXPECTED = {
    'onProposal': """()
bb0: _90 = const false; _89 = const false; _92 = const false; _91 = const false; _90 = const true; _91 = const true; _89 = const true; _5 = copy Proposal.view; _7 = &_3; _87 = no_retag copy Core.crypto; _93 = copy (_87.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _8 = &(*_93); _6 = message::Proposal::block_hash(move _7, copy _8) => bb1;
bb1: _10 = &_3; _88 = no_retag copy Core.crypto; _94 = copy (_88.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _11 = &(*_94); _9 = message::Proposal::att_digest(move _10, copy _11) => bb2;
bb2: _14 = &Core.proposal; _13 = @Option::<machine::Held>::as_ref(move _14) => bb3;
bb3: _16 = &_5; _17 = &_6; _18 = &_9; _19 = &Proposal.sig; _15 = {closure on_proposal::{closure#0}} { w: move _16, bh: move _17, ad: move _18, p: move _19 }; _12 = @Option::<&machine::Held>::is_some_and::<{closure on_proposal::{closure#0}}>(move _13, move _15) => bb4;
bb4: switchInt(copy _12) -> [0: bb5, otherwise: bb10];
bb5: _21 = &Core.topo; _20 = Topology::leader(move _21, copy _5) => bb6;
bb6: _27 = &(*_1); _28 = &Core.cfg; _26 = Core::verifier(move _27, copy _28) => bb7;
bb7: _25 = &_26; _29 = &_3; _24 = Verifier::<'_>::verify_proposal_signature(move _25, copy _20, copy _29) => bb8;
bb8: _23 = &_24; _22 = std::result::Result::<(Hash32, Hash32), CertError>::is_ok(move _23) => bb9;
bb9: switchInt(copy _22) -> [0: bb39, otherwise: bb10];
bb10: _31 = &_3; _30 = proposal::<impl Core>::check_held(copy _1, copy _31, copy _6, copy _9) => bb11;
bb11: switchInt(move _30) -> [0: bb14, otherwise: bb12];
bb12: switchInt(copy _12) -> [0: bb39, otherwise: bb13];
bb13: _91 = const false; _34 = move Proposal.header; _89 = const false; _35 = move _4; _33 = PayloadManifest { header: move _34, availability: move _35 }; _32 = proposal::<impl Core>::on_manifest(copy _1, move _33) => bb77;
bb14: _36 = copy Core.height; _38 = &_3; _37 = proposal::<impl Core>::check_justify(copy _1, copy _38) => bb15;
bb15: _39 = discriminant(_37); switchInt(move _39) -> [1: bb16, 0: bb17, otherwise: bb76];
bb16: _40 = copy ((_37 as Some).0: message::Defect); _90 = const false; _91 = const false; _41 = move _3; _0 = proposal::<impl Core>::signed_defect(copy _1, move _41, copy _40) => bb78;
bb17: _43 = &(*_1); _42 = Core::same_height(move _43, copy _36) => bb18;
bb18: switchInt(move _42) -> [0: bb39, otherwise: bb19];
bb19: _45 = &_3; _44 = proposal::<impl Core>::check_held(copy _1, copy _45, copy _6, copy _9) => bb20;
bb20: switchInt(move _44) -> [0: bb25, otherwise: bb21];
bb21: _48 = &Core.proposal; _47 = @Option::<machine::Held>::as_ref(move _48) => bb22;
bb22: _50 = &_6; _51 = &_9; _49 = {closure on_proposal::{closure#1}} { bh: move _50, ad: move _51 }; _46 = @Option::<&machine::Held>::is_some_and::<{closure on_proposal::{closure#1}}>(move _47, move _49) => bb23;
bb23: switchInt(move _46) -> [0: bb39, otherwise: bb24];
bb24: _91 = const false; _54 = move Proposal.header; _89 = const false; _55 = move _4; _53 = PayloadManifest { header: move _54, availability: move _55 }; _52 = proposal::<impl Core>::on_manifest(copy _1, move _53) => bb79;
bb25: _57 = copy Core.view; _56 = @behind(copy _5, move _57); switchInt(move _56) -> [0: bb27, otherwise: bb26];
bb26: _59 = &Core.wants; _60 = &_6; _58 = BTreeMap::<Hash32, Want>::contains_key::<Hash32>(move _59, copy _60) => bb28;
bb27: _67 = copy Core.view; _66 = @ahead(copy _5, move _67); switchInt(move _66) -> [0: bb31, otherwise: bb39];
bb28: switchInt(move _58) -> [0: bb39, otherwise: bb29];
bb29: _64 = &Proposal.header; _63 = <BlockHeader as Clone>::clone(move _64) => bb30;
bb30: _89 = const false; _65 = move _4; _62 = PayloadManifest { header: move _63, availability: move _65 }; _61 = proposal::<impl Core>::on_manifest(copy _1, move _62) => bb80;
bb31: _70 = &_3; _69 = proposal::<impl Core>::check_parent(copy _1, copy _70) => bb32;
bb32: _72 = &(*_1); _73 = &_3; _74 = &_6; _71 = {closure on_proposal::{closure#2}} { self: move _72, p: move _73, bh: move _74 }; _68 = @Option::<Defect>::or_else::<{closure on_proposal::{closure#2}}>(move _69, move _71) => bb33;
bb33: _75 = discriminant(_68); switchInt(move _75) -> [1: bb34, 0: bb35, otherwise: bb76];
bb34: _76 = copy ((_68 as Some).0: message::Defect); _90 = const false; _91 = const false; _77 = move _3; _0 = proposal::<impl Core>::signed_defect(copy _1, move _77, copy _76) => bb81;
bb35: _80 = &Proposal.header; _79 = <BlockHeader as Clone>::clone(move _80) => bb36;
bb36: _89 = const false; _81 = move _4; _92 = const true; _78 = PayloadManifest { header: move _79, availability: move _81 }; _83 = @Option::<&types::PublicKey>::Some(copy _2); _90 = const false; _91 = const false; _84 = move _3; _82 = proposal::<impl Core>::accept_proposal(copy _1, move _83, move _84, copy _6, copy _9) => bb37;
bb37: _92 = const false; _86 = move _78; _85 = proposal::<impl Core>::on_manifest(copy _1, move _86) => bb38;
bb38: _92 = const false; goto -> bb41;
bb39: switchInt(copy _89) -> [0: bb40, otherwise: bb44];
bb40: switchInt(copy _91) -> [0: bb61, otherwise: bb62];
bb41: return;
bb44: drop(_4) => bb40;
bb45: _90 = const false; goto -> bb41;
bb54: drop(Proposal.sig) => bb45;
bb55: switchInt(copy _90) -> [0: bb45, otherwise: bb54];
bb56: drop(Proposal.parent_qc) => bb55;
bb57: switchInt(copy _90) -> [0: bb55, otherwise: bb56];
bb58: drop(Proposal.exclusion) => bb57;
bb59: switchInt(copy _90) -> [0: bb57, otherwise: bb58];
bb60: drop(Proposal.justify) => bb59;
bb61: switchInt(copy _90) -> [0: bb59, otherwise: bb60];
bb62: drop(Proposal.header) => bb61;
bb76: unreachable;
bb77: goto -> bb39;
bb78: goto -> bb39;
bb79: goto -> bb39;
bb80: goto -> bb39;
bb81: goto -> bb39;""",
    'headerCall': """@Option<Defect>
bb0: _3 = no_retag copy (_1.0: &machine::Core); _4 = no_retag copy (_1.1: &message::Proposal); _5 = no_retag copy (_1.2: &types::Hash32); _2 = copy (*_5); _0 = proposal::<impl Core>::check_header(copy _3, copy _4, move _2) => bb1;
bb1: return;""",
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
    'justifyDefect': """@Option<Defect>
bb0: _5 = copy Proposal.view; _6 = &Proposal.justify; _4 = (move _5, move _6); switchInt(copy (_4.0: u64)) -> [0: bb2, otherwise: bb1];
bb1: _33 = no_retag copy (_4.1: &@Option<message::TimeoutCert>); _8 = discriminant((*_33)); switchInt(move _8) -> [0: bb5, 1: bb4, otherwise: bb3];
bb2: _34 = no_retag copy (_4.1: &@Option<message::TimeoutCert>); _7 = discriminant((*_34)); switchInt(move _7) -> [0: bb7, 1: bb6, otherwise: bb3];
bb3: unreachable;
bb4: _14 = copy (_4.0: u64); _35 = no_retag copy (_4.1: &@Option<message::TimeoutCert>); _15 = &(((*_35) as Some).0: message::TimeoutCert); _18 = copy TimeoutCert.height; _17 = @justifyHeight(move _18, copy _2); switchInt(move _17) -> [0: bb9, otherwise: bb15];
bb5: _13 = Defect::MissingJustify; _0 = @Option::<Defect>::Some(move _13); goto -> bb18;
bb6: _12 = Defect::UnexpectedJustify; _0 = @Option::<Defect>::Some(move _12); goto -> bb18;
bb7: _10 = &Proposal.exclusion; _9 = @Option::<Box<TimeoutCert>>::is_some(move _10) => bb8;
bb8: _11 = Defect::UnexpectedJustify; _0 = core::bool::<impl bool>::then_some::<Defect>(move _9, move _11) => bb22;
bb9: _22 = copy TimeoutCert.view; _21 = @Option::<u64>::Some(move _22); _20 = &_21; _24 = core::num::<impl u64>::checked_sub(copy _14, const @justifyOffset_u64) => bb10;
bb10: _23 = &_24; _19 = <@Option<u64> as PartialEq>::@justifyView(move _20, move _23) => bb11;
bb11: switchInt(move _19) -> [0: bb12, otherwise: bb15];
bb12: _26 = &mut _3; _27 = (copy _15,); _25 = <impl FnMut(&TimeoutCert) -> bool as FnMut<(&TimeoutCert,)>>::call_mut(move _26, move _27) => bb13;
bb13: switchInt(move _25) -> [0: bb15, otherwise: bb14];
bb14: _29 = &Proposal.exclusion; _28 = @Option::<Box<TimeoutCert>>::as_deref(move _29) => bb16;
bb15: _16 = const true; goto -> bb17;
bb16: _31 = &mut _3; _30 = {closure justify_defect::{closure#0}} { tc: copy _15, verify: move _31 }; _16 = @Option::<&TimeoutCert>::is_some_and::<{closure justify_defect::{closure#0}}>(move _28, move _30) => bb23;
bb17: _32 = Defect::InvalidJustify; _0 = core::bool::<impl bool>::then_some::<Defect>(move _16, move _32) => bb24;
bb18: drop(_3) => bb19;
bb19: return;
bb22: goto -> bb18;
bb23: goto -> bb17;
bb24: goto -> bb18;""",
    'justifyWitness': """bool
bb0: _6 = no_retag copy (_1.0: &message::TimeoutCert); _3 = TimeoutCert::permits_fresh_with(copy _6, copy _2) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _7 = no_retag copy (_1.1: &mut impl FnMut(&TimeoutCert) -> bool); _5 = (copy _2,); _4 = <impl FnMut(&TimeoutCert) -> bool as FnMut<(&TimeoutCert,)>>::call_mut(copy _7, move _5) => bb4;
bb3: _0 = const true; goto -> bb5;
bb4: _0 = Not(move _4); goto -> bb5;
bb5: return;""",
    'permits': """bool
bb0: _4 = &_1.instance; _5 = &_2.instance; _3 = <Hash32 as PartialEq>::eq(move _4, move _5) => bb1;
bb1: switchInt(move _3) -> [0: bb7, otherwise: bb2];
bb2: _7 = &_1.epoch; _8 = &_2.epoch; _6 = <EpochId as PartialEq>::eq(move _7, move _8) => bb3;
bb3: switchInt(move _6) -> [0: bb7, otherwise: bb4];
bb4: _10 = copy _1.height; _11 = copy _2.height; _9 = Eq(move _10, move _11); switchInt(move _9) -> [0: bb7, otherwise: bb5];
bb5: _13 = copy _2.view; _14 = copy _1.view; _12 = @upper(move _13, move _14); switchInt(move _12) -> [0: bb7, otherwise: bb6];
bb6: _16 = &_1.high_pqc; _15 = @Option::<Qc>::as_ref(move _16) => bb8;
bb7: _0 = const false; goto -> bb9;
bb8: _17 = {closure permits_fresh_with::{closure#0}} { witness: copy _2 }; _0 = @Option::<&Qc>::is_some_and::<{closure permits_fresh_with::{closure#0}}>(move _15, move _17) => bb9;
bb9: return;""",
    'permitsHigh': """bool
bb0: _4 = copy Qc.view; _9 = no_retag copy (_1.0: &message::TimeoutCert); _5 = copy TimeoutCert.view; _3 = @lower(move _4, move _5); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _10 = no_retag copy (_1.0: &message::TimeoutCert); _7 = &TimeoutCert.high_pqc; _6 = @Option::<Qc>::as_ref(move _7) => bb3;
bb2: _0 = const false; goto -> bb4;
bb3: _8 = {closure permits_fresh_with::{closure#0}::{closure#0}} { high: copy _2 }; _0 = @Option::<&Qc>::is_none_or::<{closure permits_fresh_with::{closure#0}::{closure#0}}>(move _6, move _8) => bb4;
bb4: return;""",
    'permitsDifferent': """bool
bb0: _3 = &_2.block_hash; _5 = no_retag copy (_1.0: &message::Qc); _4 = &_5.block_hash; _0 = <Hash32 as PartialEq>::@other(move _3, move _4) => bb1;
bb1: return;""",
    'requiredHigh': """@Option<&Qc>
bb0: _6 = &Proposal.justify; _5 = @Option::<TimeoutCert>::as_ref(move _6) => bb1;
bb1: _4 = <@Option<&TimeoutCert> as Try>::branch(move _5) => bb2;
bb2: _7 = discriminant(_4); switchInt(move _7) -> [0: bb4, 1: bb5, otherwise: bb3];
bb3: unreachable;
bb4: _8 = copy ((_4 as Continue).0: &message::TimeoutCert); _3 = &TimeoutCert.high_pqc; _2 = @Option::<Qc>::as_ref(move _3) => bb6;
bb5: _0 = <@Option<&Qc> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb7;
bb6: _9 = {closure required_high::{closure#0}} { self: copy _1 }; _0 = @Option::<&Qc>::filter::<{closure required_high::{closure#0}}>(move _2, move _9) => bb7;
bb7: return;""",
    'requiredFilter': """bool
bb0: _4 = no_retag copy (_1.0: &message::Proposal); _3 = &Proposal.exclusion; _0 = @Option::<Box<TimeoutCert>>::is_none(move _3) => bb1;
bb1: return;""",
    'attachments': """Hash32
bb0: _4 = &Proposal.justify; _3 = @Option::<TimeoutCert>::as_ref(move _4) => bb1;
bb1: _6 = &Proposal.parent_qc; _5 = @Option::<Qc>::as_ref(move _6) => bb2;
bb2: _8 = &Proposal.exclusion; _7 = @Option::<Box<TimeoutCert>>::as_deref(move _8) => bb3;
bb3: _0 = att_digest(copy _2, move _3, move _5, move _7) => bb4;
bb4: return;""",
    'checkHeader': """@Option<Defect>
bb0: _4 = copy Core.instance; _5 = copy Core.height; _7 = copy (Core.tip.1: types::Hash32); _8 = copy (Core.tip.2: types::Hash32); _6 = (move _7, move _8); _9 = &Core.cfg; _10 = &Core.topo; _0 = message::Proposal::header_defect::<{closure check_header::{closure#0}}>(copy _2, move _4, move _5, move _6, copy _9, copy _10, copy _3, const ZeroSized: {closure check_header::{closure#0}}) => bb1;
bb1: return;""",
    'enabled': """bool
bb0: _3 = discriminant(_2); switchInt(move _3) -> [9: bb4, 10: bb4, @tcRuleDefect: bb2, 16: bb3, otherwise: bb1];
bb1: _0 = const true; goto -> bb5;
bb2: _0 = Not(const machine::proposal::NO_TC_RULE); goto -> bb5;
bb3: _0 = Not(const false); goto -> bb5;
bb4: _0 = Not(const false); goto -> bb5;
bb5: return;""",
    'headerDefect': """@Option<Defect>
bb0: _9 = &Proposal.header; _13 = &((*_9).0: types::Hash32); _14 = &_2; _12 = <Hash32 as PartialEq>::ne(move _13, move _14) => bb1;
bb1: _15 = Defect::HeaderInstance; _11 = (move _12, move _15); _18 = copy ((*_9).2: u64); _17 = Ne(move _18, copy _3); _19 = Defect::HeaderHeight; _16 = (move _17, move _19); _22 = &((*_9).1: types::EpochId); _85 = no_retag copy HeightConfig.epoch; _86 = copy (_85.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _87 = copy _86 as *const () (PtrToPtr); _88 = copy _87 as usize (Transmute); _89 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _90 = BitAnd(copy _88, copy _89); _91 = Eq(copy _90, const 0_usize); assert(copy _91, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _88) success bb30;
bb2: _24 = Defect::EpochContext; _20 = (move _21, move _24); _27 = &((*_9).4: types::Hash32); _28 = &(_4.0: types::Hash32); _26 = <Hash32 as PartialEq>::ne(move _27, move _28) => bb3;
bb3: _29 = Defect::ParentHash; _25 = (move _26, move _29); _32 = &((*_9).5: types::Hash32); _33 = &(_4.1: types::Hash32); _31 = <Hash32 as PartialEq>::ne(move _32, move _33) => bb4;
bb4: _34 = Defect::ParentResult; _30 = (move _31, move _34); _37 = copy ((*_9).8: u32); _38 = copy (HeightConfig.params.4: u32); _36 = Gt(move _37, move _38); _39 = Defect::PayloadTooLarge; _35 = (move _36, move _39); _42 = copy ((*_9).8: u32); _41 = Eq(move _42, const 0_u32); _43 = Defect::EmptyPayload; _40 = (move _41, move _43); _10 = [move _11, move _16, move _20, move _25, move _30, move _35, move _40]; _46 = <[(bool, Defect); 7] as IntoIterator>::into_iter(copy _10) => bb5;
bb5: _45 = &mut _46; _48 = &_8; _47 = {closure header_defect::{closure#0}} { enabled: move _48 }; _44 = <std::array::IntoIter<(bool, Defect), 7> as Iterator>::find::<{closure header_defect::{closure#0}}>(move _45, move _47) => bb6;
bb6: _49 = discriminant(_44); switchInt(move _49) -> [1: bb7, 0: bb8, otherwise: bb32];
bb7: _50 = copy (((_44 as Some).0: (bool, message::Defect)).1: message::Defect); _0 = @Option::<Defect>::Some(copy _50); drop(_46) => bb23;
bb8: drop(_46) => bb9;
bb9: _51 = copy Proposal.view; _53 = message::Proposal::required_high(copy _1) => bb10;
bb10: _55 = &_51; _56 = &_8; _54 = {closure header_defect::{closure#1}} { w: move _55, enabled: move _56 }; _52 = @Option::<&Qc>::filter::<{closure header_defect::{closure#1}}>(move _53, move _54) => bb11;
bb11: _57 = discriminant(_52); switchInt(move _57) -> [1: bb12, 0: bb14, otherwise: bb32];
bb12: _58 = copy ((_52 as Some).0: &message::Qc); _60 = &_7; _61 = &Qc.block_hash; _59 = <Hash32 as PartialEq>::@tcRule(move _60, move _61) => bb13;
bb13: _62 = Defect::TcRule; _0 = core::bool::<impl bool>::then_some::<Defect>(move _59, move _62) => bb33;
bb14: _66 = copy ((*_9).3: u64); _65 = Ne(move _66, copy _51); _67 = Defect::OriginView; _64 = (move _65, move _67); _70 = copy ((*_9).9: u32); _71 = Topology::leader(copy _6, copy _51) => bb15;
bb15: _69 = Ne(move _70, move _71); _72 = Defect::Proposer; _68 = (move _69, move _72); _75 = &((*_9).10: @Vec<types::PublicKey>); _78 = &HeightConfig.committee; _77 = Topology::skipped_leader_keys(copy _6, copy _78, copy _51) => bb16;
bb16: _76 = &_77; _74 = <@Vec<types::PublicKey> as PartialEq>::ne(move _75, move _76) => bb17;
bb17: _79 = Defect::SkippedLeaders; _73 = (move _74, move _79); _63 = [move _64, move _68, move _73]; drop(_77) => bb18;
bb18: _82 = <[(bool, Defect); 3] as IntoIterator>::into_iter(copy _63) => bb19;
bb19: _81 = &mut _82; _84 = &_8; _83 = {closure header_defect::{closure#2}} { enabled: move _84 }; _80 = <std::array::IntoIter<(bool, Defect), 3> as Iterator>::find::<{closure header_defect::{closure#2}}>(move _81, move _83) => bb20;
bb20: _0 = @Option::<(bool, Defect)>::map::<Defect, {closure header_defect::{closure#3}}>(move _80, const ZeroSized: {closure header_defect::{closure#3}}) => bb21;
bb21: drop(_82) => bb22;
bb22: drop(_8) => bb24;
bb23: drop(_8) => bb24;
bb24: return;
bb30: _92 = copy _86 as *const () (PtrToPtr); _93 = copy _92 as usize (Transmute); _94 = Eq(copy _93, const 0_usize); _95 = BitAnd(copy _94, const true); _96 = Not(copy _95); assert(copy _96, "null reference produced") success bb31;
bb31: _23 = &((*_86).1: types::EpochId); _21 = <EpochId as PartialEq>::ne(move _22, move _23) => bb2;
bb32: unreachable;
bb33: goto -> bb23;""",
    'headerFilter': """bool
bb0: _7 = no_retag copy (_1.0: &u64); _4 = copy (*_7); _3 = @tcRuleView(move _4, const 0_u64); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _8 = no_retag copy (_1.1: &impl Fn(Defect) -> bool); _6 = Defect::TcRule; _5 = (move _6,); _0 = <impl Fn(Defect) -> bool as Fn<(Defect,)>>::call(copy _8, move _5) => bb3;
bb2: _0 = const false; goto -> bb3;
bb3: return;""",
    'accept': """()
bb0: _33 = const false; _32 = const false; _33 = const true; _8 = &_3; _7 = message::Proposal::required_high(move _8) => bb1;
bb1: _10 = &Proposal.view; _9 = {closure accept_proposal::{closure#0}} { p: move _10 }; _6 = @Option::<&Qc>::filter::<{closure accept_proposal::{closure#0}}>(move _7, move _9) => bb2;
bb2: _11 = @Option::<&Qc>::map::<Hash32, {closure accept_proposal::{closure#1}}>(copy _6, const ZeroSized: {closure accept_proposal::{closure#1}}) => bb3;
bb3: _15 = &Core.blocks; _16 = &_4; _14 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _15, copy _16) => bb4;
bb4: _13 = Not(move _14); _18 = &(*_1); _19 = &Proposal.view; _20 = &_2; _21 = &_6; _17 = {closure accept_proposal::{closure#2}} { self: move _18, p: move _19, from: move _20, q: move _21 }; _12 = core::bool::<impl bool>::then::<@Vec<types::PublicKey>, {closure accept_proposal::{closure#2}}>(move _13, move _17) => bb5;
bb5: _32 = const true; _33 = const false; _24 = move _3; _23 = machine::Held { p: move _24, bh: copy _4, ad: copy _5, expected: copy _11 }; _22 = @Option::<machine::Held>::Some(move _23); drop(Core.proposal) => bb6;
bb6: Core.proposal = move _22; _26 = copy Core.now; _25 = @Option::<u64>::Some(move _26); Core.t_prop = move _25; _27 = discriminant(_12); switchInt(move _27) -> [1: bb8, 0: bb9, otherwise: bb17];
bb8: _32 = const false; _28 = move ((_12 as Some).0: @Vec<types::PublicKey>); _30 = copy Core.height; _29 = machine::sync::<impl Core>::want(copy _1, copy _4, move _30, copy _28) => bb18;
bb9: _31 = proposal::<impl Core>::maybe_execute(copy _1) => bb10;
bb10: _32 = const false; return;
bb17: unreachable;
bb18: goto -> bb9;""",
    'acceptFilter': """bool
bb0: _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _3 = @acceptView(move _4, const 0_u64); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _0 = Not(const machine::proposal::NO_TC_RULE); goto -> bb3;
bb2: _0 = const false; goto -> bb3;
bb3: return;""",
    'acceptField': """Hash32
bb0: _0 = copy Qc.@expectedField; return;""",
    'certified': """@Vec<Hash32>
bb0: _3 = @Vec::<Hash32>::new() => bb1;
bb1: _6 = &Core.proposal; _5 = @Option::<machine::Held>::as_ref(move _6) => bb2;
bb2: _8 = &_2; _7 = {closure certified_results::{closure#0}} { bh: move _8 }; _4 = @Option::<&machine::Held>::filter::<{closure certified_results::{closure#0}}>(move _5, move _7) => bb3;
bb3: _9 = discriminant(_4); switchInt(move _9) -> [1: bb4, 0: bb5, otherwise: bb12];
bb4: _10 = copy ((_4 as Some).0: &machine::Held); _12 = &mut _3; _13 = copy machine::Held.expected; _11 = <@Vec<Hash32> as Extend<Hash32>>::extend::<@Option<Hash32>>(move _12, move _13) => bb13;
bb5: _16 = &Core.high_pqc; _15 = @Option::<Qc>::as_ref(move _16) => bb6;
bb6: _18 = &_2; _17 = {closure certified_results::{closure#1}} { bh: move _18 }; _14 = @Option::<&Qc>::filter::<{closure certified_results::{closure#1}}>(move _15, move _17) => bb7;
bb7: _19 = discriminant(_14); switchInt(move _19) -> [1: bb8, 0: bb9, otherwise: bb12];
bb8: _20 = copy ((_14 as Some).0: &message::Qc); _22 = &mut _3; _23 = copy Qc.@lockResult; _21 = @Vec::<Hash32>::push(move _22, move _23) => bb14;
bb9: _0 = move _3; return;
bb12: unreachable;
bb13: goto -> bb5;
bb14: goto -> bb9;""",
    'certifiedHeld': """bool
bb0: _4 = no_retag copy (*_2); _3 = &machine::Held.@heldField; _5 = no_retag copy (_1.0: &types::Hash32); _0 = <Hash32 as PartialEq>::eq(move _3, copy _5) => bb1;
bb1: return;""",
    'certifiedLock': """bool
bb0: _4 = no_retag copy (*_2); _3 = &Qc.@lockField; _5 = no_retag copy (_1.0: &types::Hash32); _0 = <Hash32 as PartialEq>::eq(move _3, copy _5) => bb1;
bb1: return;""",
}

FIELDS = {"result": "result", "block_hash": "blockHash", "bh": "bh", "ad": "ad"}


def render(ops):
    o = {name: common.LEAN_OPS.get(op, op) for name, op in ops.items()}
    for key in ("expectedField", "lockField", "lockResult", "heldField"):
        o[key] = FIELDS[ops[key]]
    require(ops["tcRuleDefect"] == "12", f"TC-rule discriminant {ops['tcRuleDefect']}")
    return LEAN_TEMPLATE.format(**o)


LEAN_TEMPLATE = """-- Generated by scripts/formal/sumeragi_justify_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.VotePool

/-! # Compiled justification rule

The normal-return projection of the reviewed MIR of `on_proposal`,
`check_justify` and its closure, `Proposal::justify_defect`, `check_header` and
its `enabled` closure, `Proposal::header_defect`, `Proposal::required_high`,
`TimeoutCert::permits_fresh_with` and their TC-rule closures,
`accept_proposal` and `certified_results` (`machine/proposal.rs`,
`message.rs`). `NO_TC_RULE` is `{noTcRule}` and `Defect::TcRule` is the
discriminant the `enabled` closure maps to `!NO_TC_RULE`.

Results of calls are observations: the step-1 signature check, the two
`check_held` calls, `same_height`, `verify_tc_cached` (inside the
`check_justify` closure, read only after the height and view tests),
`check_parent`, the first seven header checks, and the fresh-proposal checks.
`Core.view` is read after `check_justify`, which may advance the view.

The optional witness is checked after the first TC. The two context
comparisons are observations. Bounds are `high.view {lower} witness.view`
and `witness.view {upper} tc.view`, with `other.block {other} high.block`.
The reviewed `Proposal::att_digest` passes all three attachments. The digest
implementation and signature binding remain assumptions.

Read from the MIR: the justification height test `{justifyHeight}`, the view
test `{justifyView}` against `view.checked_sub({justifyOffset})`, the TC-rule
comparison `{tcRule}` of `bh` with `Q.{lockField}`, the TC-rule view filter
`{tcRuleView} 0`, the `accept_proposal` view filter `{acceptView} 0`, the expected
field `Q.{expectedField}`, the `certified_results` fields `Held.{heldField}`,
`Q.{lockField}` and `Q.{lockResult}`, and the on-proposal view tests `{behind}` and
`{ahead}`. -/
namespace Sumeragi.CompiledJustifyProgram

open VotePool (QC)

/-- `NO_TC_RULE`. -/
def noTcRule : Bool := {noTcRule}

/-- The fields of a TC the acceptance path reads. `instanceOk` is
`tc.instance == self.instance`. -/
structure TcHead where
  height : UInt64
  view : UInt64
  instanceOk : Bool
  high : Option QC
  deriving DecidableEq, Repr

/-- Second verifier observation for `Proposal.exclusion`. The context checks
compare the witness directly with the preceding TC. -/
structure Exclusion where
  tc : TcHead
  sameInstance : Bool
  sameEpoch : Bool
  verified : Bool
  deriving DecidableEq, Repr

def permitsFresh (tc : TcHead) (w : Exclusion) : Bool :=
  w.sameInstance && w.sameEpoch && tc.height == w.tc.height &&
    decide (w.tc.view {upper} tc.view) && tc.high.any (fun q =>
      decide (q.fields.view {lower} w.tc.view) &&
      w.tc.high.all (fun a => a.fields.value.blockHash {other} q.fields.value.blockHash))

/-- After validation, only a proposal without an exclusion must follow its high. -/
def required (justify : Option TcHead) (exclusion : Option Exclusion) : Option TcHead :=
  if exclusion.isNone then justify else none

/-- The defects this projection distinguishes. -/
inductive Defect where
  | unexpectedJustify
  | missingJustify
  | invalidJustify
  | tcRule
  | other
  deriving DecidableEq, Repr

/-- `u64::checked_sub`. -/
def checkedSub (a b : UInt64) : Option UInt64 := if a < b then none else some (a - b)

/-- `p.justify_defect(height, |tc| tc.instance == self.instance && self.verify_tc_cached(tc))`.
`verified` is the `verify_tc_cached` result, read only after the other tests. -/
def justifyDefect (view : UInt64) (justify : Option TcHead) (height : UInt64) (verified : Bool)
    (exclusion : Option Exclusion) : Option Defect :=
  if view == 0 then
    match justify with
    | none => if exclusion.isSome then some .unexpectedJustify else none
    | some _ => some .unexpectedJustify
  else
    match justify with
    | none => some .missingJustify
    | some tc =>
      if tc.height {justifyHeight} height then some .invalidJustify
      else if some tc.view {justifyView} checkedSub view {justifyOffset} then some .invalidJustify
      else if !(tc.instanceOk && verified) then some .invalidJustify
      else if exclusion.any (fun w => !(permitsFresh tc w && w.tc.instanceOk && w.verified))
        then some .invalidJustify
      else none

/-- `p.justify.and_then(|tc| tc.high_pqc.as_ref())`. -/
def carried (justify : Option TcHead) : Option QC := justify.bind TcHead.high

/-- `header_defect` after its first seven checks (`first`): the TC rule for a re-proposal,
otherwise the fresh-proposal checks (`fresh`). -/
def headerDefect (first : Option Defect) (view : UInt64) (justify : Option TcHead) (bh : Nat)
    (fresh : Option Defect) : Option Defect :=
  match first with
  | some d => some d
  | none =>
    match (carried justify).filter (fun _ => decide (view {tcRuleView} 0) && !noTcRule) with
    | some q => if bh {tcRule} q.fields.value.{lockField} then some .tcRule else none
    | none => fresh

/-- `Held` as `accept_proposal` stores it. -/
structure Held where
  view : UInt64
  bh : Nat
  expected : Option Nat
  deriving DecidableEq, Repr

/-- `accept_proposal(from, p, bh, ad)`: the stored `Held`. -/
def accept (view : UInt64) (justify : Option TcHead) (bh : Nat) : Held :=
  ⟨view, bh, ((carried justify).filter (fun _ => decide (view {acceptView} 0) && !noTcRule)).map
    (fun q => q.fields.value.{expectedField})⟩

/-- `certified_results(bh)` for the held proposal and the lock. -/
def certifiedResults (held : Option Held) (lock : Option QC) (bh : Nat) : List Nat :=
  (match held.filter (fun h => h.{heldField} == bh) with
    | some h => h.expected.toList
    | none => []) ++
  (match lock.filter (fun q => q.fields.value.{lockField} == bh) with
    | some q => [q.fields.value.{lockResult}]
    | none => [])

/-- Observations of one `on_proposal(from, p, availability)` call. -/
structure ProposalIn where
  view : UInt64
  justify : Option TcHead
  /-- `p.block_hash(crypto)`. -/
  bh : Nat
  /-- Step 1: the byte-identical held proposal, or `verify_proposal_signature` returned `Ok`. -/
  admitted : Bool
  /-- The first `check_held`. -/
  heldBefore : Bool
  /-- `Core.height` before `check_justify`. -/
  height : UInt64
  /-- `verify_tc_cached(tc)` inside the `check_justify` closure. -/
  verified : Bool
  /-- `same_height(h0)` after `check_justify`. -/
  same : Bool
  /-- The second `check_held`. -/
  heldAfter : Bool
  /-- `Core.view` after `check_justify`. -/
  coreView : UInt64
  /-- `check_parent(&p)`. -/
  parent : Option Defect
  /-- The first seven checks of `header_defect`. -/
  first : Option Defect
  /-- The fresh-proposal checks of `header_defect`. -/
  fresh : Option Defect
  exclusion : Option Exclusion
  deriving DecidableEq, Repr

/-- `check_justify` runs `on_verified_tc(tc, true)`. -/
def justifyEnters (i : ProposalIn) : Option TcHead :=
  match justifyDefect i.view i.justify i.height i.verified i.exclusion with
  | some _ => none
  | none => i.justify

/-- The `Held` that `on_proposal` passes to `accept_proposal(Some(from), ..)`, if it does. -/
def onProposalAccepts (i : ProposalIn) : Option Held :=
  if !i.admitted then none else
  if i.heldBefore then none else
  match justifyDefect i.view i.justify i.height i.verified i.exclusion with
  | some _ => none
  | none =>
    if !i.same then none else
    if i.heldAfter then none else
    if i.view {behind} i.coreView then none else
    if i.view {ahead} i.coreView then none else
    match i.parent with
    | some _ => none
    | none =>
      match headerDefect i.first i.view (required i.justify i.exclusion) i.bh i.fresh with
      | some _ => none
      | none => some (accept i.view (required i.justify i.exclusion) i.bh)

end Sumeragi.CompiledJustifyProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, JUSTIFY_EXPECTED, "justification rule")
    return render(ops)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled justification rule matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
