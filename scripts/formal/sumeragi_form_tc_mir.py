#!/usr/bin/env python3
"""Compile the reducer's local TC formation (`form_tc`, `try_form_tc`) from the pinned rustc MIR.

A timeout certificate the node forms itself never passes `verify_tc`: `try_form_tc`
hands it straight to `on_verified_tc`. This translator reads the complete normal
basic blocks of

* `form_tc` (`crypto.rs`) and its five closures (the SR11 order
  `b.hq().cmp(&a.hq()).then(a.signer.cmp(&b.signer))`, the attached-QC clone,
  the signer key, the signature and the entry constructor), and
  `aggregate_certificate`;
* `Core::try_form_tc` (`machine/timeout.rs`) and its two closures (`high_tc`
  below the view, same view), and `Core::n`;
* `TimeoutVote::hq` with its closure, `TimeoutVote::preimage` and
  `TimeoutVote::load_preimage` with its closure (`message.rs`);
* `Verifier::verify_timeout_signature` with its promoted `VoteKind::Prepare`,
  `Verifier::verify_timeout` and its two closures (`crypto.rs`): the check a
  received timeout passes before `timeout_insert` pools it. A timeout with a load
  attestation (§2.1) carries the aggregate of its two signatures under one key,
  checked by `verify_aggregate_multi` over the timeout and load preimages;

and checks them against reviewed templates. It requires the programs that
`sumeragi_verifier_mir.py` reviews (`verify_qc`, `key`, `Committee::q`,
`quorum`, `reject_if`, the derived equalities) to match, and the four physical
`Bitmap` operations (`new`, `get`, `set`, `is_well_formed`) to lower to the
reviewed `CompiledPoolProgram.bitmapNew`, `bitmapGet`, `bitmapSet` and
`bitmapWell` (`sumeragi_pool_mir.bitmap_program`).

The comparisons that decide the result (the `timeouts.len() < q` test, the
height and view mismatch tests, `same.len() >= q`, the `high_tc` view test, the
same-view filter, the carried QC's height test and its `hq > view` test) and
the promoted `VoteKind` are read from the MIR and written into the generated
Lean. Every other instruction, block, terminator and call must match its
template exactly: a changed, added, dropped or reordered statement fails with
`Unsupported`.

Trusted collection semantics: `<[T]>::sort_by` and `sort_by_key` are
`List.mergeSort` with the closure's `≤` (both are stable sorts of a total
preorder, so they agree), `Vec::truncate(q)` is `List.take q`, `first` is
`List.head?`, `Iterator::flatten`, `filter`, `map` and `collect` are their list
counterparts, and the derived `Ord` of `Option<u64>` puts `None` first
(`CompiledTcVerifierProgram.hqLt`), as does its derived `>` in the pinned load
range test `loaded_since > Some(view)` (MLA3 constant in the template). The
results of the `Crypto` trait object's `verify`, `verify_aggregate_multi` and
`aggregate`, and the bytes of `tmo_preimage`, are observations: the generated
program takes them as parameters; the bytes of `load_preimage` are
`CompiledTcVerifierProgram.loadBytes`. `vec![pk]` (`Box::new_uninit`, its
alignment and null checks, `box_assume_init_into_vec_unsafe`) is the one-element
list `[pk]`. Debug-scope and storage markers are
skipped; cleanup blocks and unwind edges are not interpreted.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_pool_mir as pool  # noqa: E402
import sumeragi_verifier_mir as verifier  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledFormTcProgram.lean"
SRC = "crates/iroha_sumeragi/src/"
CRYPTO = SRC + "crypto.rs"
MESSAGE = SRC + "message.rs"
TIMEOUT = SRC + "machine/timeout.rs"
MACHINE = SRC + "machine/mod.rs"
STRUCTS = ("TimeoutVote", "TimeoutCert", "TcEntry", "Qc", "Core")


def require(test, detail):
    if not test:
        raise Unsupported(f"form_tc MIR: {detail}")


FREE_PROGRAMS = {
    "formTc": ("form_tc", "_1: &dyn Crypto, _2: usize, _3: &[&TimeoutVote]"),
    "highFirst": ("form_tc::{closure#0}", None),
    "highOf": ("form_tc::{closure#1}", None),
    "signerKey": ("form_tc::{closure#2}", None),
    "sigOf": ("form_tc::{closure#3}", None),
    "entryOf": ("form_tc::{closure#4}", None),
    "aggregateCertificate": ("aggregate_certificate", "_1: &dyn Crypto, _2: &[Signature]"),
}
IMPL_PROGRAMS = {
    "tryFormTc": (TIMEOUT, "try_form_tc", "_1: &mut Core, _2: u64"),
    "highTcBelow": (TIMEOUT, "try_form_tc::{closure#0}", None),
    "sameView": (TIMEOUT, "try_form_tc::{closure#1}", None),
    "coreN": (MACHINE, "n", "_1: &Core"),
    "hq": (MESSAGE, "hq", "_1: &TimeoutVote"),
    "hqView": (MESSAGE, "hq::{closure#0}", None),
    "timeoutPreimage": (MESSAGE, "preimage", "_1: &TimeoutVote"),
    "timeoutLoadPreimage": (MESSAGE, "load_preimage", "_1: &TimeoutVote"),
    "timeoutLoadBytes": (MESSAGE, "load_preimage::{closure#0}", None),
    "verifyTimeoutSignature": (CRYPTO, "verify_timeout_signature", "_1: &Verifier<'_>, _2: &TimeoutVote"),
    "verifyTimeout": (CRYPTO, "verify_timeout", "_1: &Verifier<'_>, _2: &TimeoutVote"),
    "verifyTimeoutHigh": (CRYPTO, "verify_timeout::{closure#0}", None),
    "highInvalid": (CRYPTO, "verify_timeout::{closure#0}::{closure#0}", None),
}
PROMOTED = {"timeoutKind": ("verify_timeout_signature", 0)}
LAYOUTS = {
    "TimeoutVote": {"instance": 0, "epoch": 1, "height": 2, "view": 3, "high_pqc": 4, "signer": 5, "sig": 6,
                    "loaded_since": 7},
    "TimeoutCert": {"instance": 0, "epoch": 1, "height": 2, "view": 3, "entries": 4, "agg_sig": 5,
                    "high_pqc": 6},
    "TcEntry": {"signer": 0, "hq": 1, "loaded_since": 2},
    "HeightConfig": {"epoch": 0, "committee": 1, "params": 2},
}
# The fields of `Core` the programs read, by index.
CORE_FIELDS = {"crypto": 1, "height": 20, "cfg": 22, "timeouts": 55, "high_tc": 57, "cert_cache": 58}

OPERATORS = {
    # name: (program, pattern with one group, allowed operators)
    "tooFew": ("formTc", r"_14 = (Lt|Le|Gt|Ge)\(move _15, copy _11\)", ("Lt", "Le", "Gt", "Ge")),
    "heightMismatch": ("formTc", r"_35 = (Ne|Eq)\(move _36, move _37\)", ("Ne", "Eq")),
    "viewMismatch": ("formTc", r"_28 = (Ne|Eq)\(move _38, move _39\)", ("Ne", "Eq")),
    "enough": ("tryFormTc", r"_16 = (Ge|Gt|Le|Lt)\(move _17, move _19\)", ("Ge", "Gt", "Le", "Lt")),
    "highTcBelow": ("highTcBelow", r"_0 = (Lt|Le|Gt|Ge)\(move _3, move _4\)", ("Lt", "Le", "Gt", "Ge")),
    "sameView": ("sameView", r"_0 = (Eq|Ne)\(move _3, move _4\)", ("Eq", "Ne")),
    "carriedHeight": ("verifyTimeoutSignature", r"_27 = (Ne|Eq)\(move _37, move _38\)", ("Ne", "Eq")),
    "carriedAbove": ("verifyTimeoutSignature", r"_44 = (Gt|Ge|Lt|Le)\(move _45, move _46\)",
                     ("Gt", "Ge", "Lt", "Le")),
}
# `sumeragi_pool_mir.bitmap_program`, reviewed; the generated Lean calls these definitions of
# `CompiledPoolProgram`.
BITMAP = """def bitmapNew (n : Nat) : List UInt8 := List.replicate ((n + 7) / 8) (0 : UInt8)

def bitmapGet (bs : List UInt8) (i : Nat) : Bool :=
  bs[(i / 8)]?.any (fun byte => (((byte.toNat >>> (i % 8)) &&& 1) == 1))

def bitmapSet (bs : List UInt8) (i : Nat) : Option (List UInt8) :=
  bs[(i / 8)]?.map (fun byte => bs.set (i / 8) (UInt8.ofNat (byte.toNat ||| (1 <<< (i % 8)))))

def bitmapWell (n : Nat) (bs : List UInt8) : Bool :=
  (if (bs.length != ((n + 7) / 8)) then false else (match bs.getLast? with | some byte => (if (n % 8 == 0) then true else ((byte.toNat >>> (n % 8)) == 0)) | none => true))
"""


def _free(mir, name, params):
    full, ps, ret, body = common.find_free(mir, name, params)
    return common.normalize(mir, ps, ret, body, name, STRUCTS)


def _layouts(mir):
    for typ, expected in LAYOUTS.items():
        require(reader.fields(mir, typ) == expected, f"changed {typ} field layout")
    core = reader.fields(mir, "Core")
    for field, index in CORE_FIELDS.items():
        require(core.get(field) == index, f"changed Core.{field}")


def programs(mir):
    _layouts(mir)
    out = {}
    for alias, (name, params) in FREE_PROGRAMS.items():
        out[alias] = _free(mir, name, params)
    for alias, (path, name, params) in IMPL_PROGRAMS.items():
        out[alias] = common.program(mir, path, name, params, STRUCTS)
    return out


def extracted(mir):
    """The programs with each deciding comparison replaced by its `@name`, and the constants."""
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = common.extract(actual[owner], pattern, name, choices)
    for name, (owner, index) in PROMOTED.items():
        ops[name] = verifier._kind(mir, owner, index)
    # The verifier programs the generated Lean calls (`verifyQc`, `key`, `committeeQ`, ...).
    checked, _ = verifier.extracted(mir)
    common.check_templates(checked, verifier.EXPECTED, "verifier")
    require(pool.bitmap_program(mir) == BITMAP, "unreviewed Bitmap MIR")
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison read from the MIR (OPERATORS).
EXPECTED = {
    'formTc': """std::result::Result<TimeoutCert, FormError>
bb0: _107 = const false; _6 = core::slice::<impl [&TimeoutVote]>::first(copy _3) => bb1;
bb1: _7 = FormError::TooFew; _5 = @Option::<&&TimeoutVote>::ok_or::<FormError>(move _6, move _7) => bb2;
bb2: _4 = <std::result::Result<&&TimeoutVote, FormError> as Try>::branch(move _5) => bb3;
bb3: _8 = discriminant(_4); switchInt(move _8) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _10 = copy ((_4 as Continue).0: &&message::TimeoutVote); _11 = quorum(copy _2) => bb7;
bb6: _9 = copy ((_4 as Break).0: std::result::Result<std::convert::Infallible, crypto::FormError>); _0 = <std::result::Result<TimeoutCert, FormError> as FromResidual<std::result::Result<Infallible, FormError>>>::from_residual(copy _9) => bb68;
bb7: _15 = PtrMetadata(copy _3); _14 = @tooFew(move _15, copy _11); _16 = FormError::TooFew; _13 = reject_if::<FormError>(move _14, move _16) => bb8;
bb8: _12 = <std::result::Result<(), FormError> as Try>::branch(move _13) => bb9;
bb9: _17 = discriminant(_12); switchInt(move _17) -> [0: bb10, 1: bb11, otherwise: bb4];
bb10: _19 = types::Bitmap::new(copy _2) => bb12;
bb11: _18 = copy ((_12 as Break).0: std::result::Result<std::convert::Infallible, crypto::FormError>); _0 = <std::result::Result<TimeoutCert, FormError> as FromResidual<std::result::Result<Infallible, FormError>>>::from_residual(copy _18) => bb68;
bb12: _20 = <&[&TimeoutVote] as IntoIterator>::into_iter(copy _3) => bb13;
bb13: _21 = move _20; goto -> bb14;
bb14: _23 = &mut _21; _22 = <std::slice::Iter<'_, &TimeoutVote> as Iterator>::next(copy _23) => bb15;
bb15: _24 = discriminant(_22); switchInt(move _24) -> [0: bb17, 1: bb16, otherwise: bb4];
bb16: _25 = copy ((_22 as Some).0: &&message::TimeoutVote); _93 = no_retag copy (*_25); _30 = &TimeoutVote.instance; _94 = no_retag copy (*_10); _31 = &TimeoutVote.instance; _29 = <Hash32 as PartialEq>::ne(move _30, move _31) => bb18;
bb17: _57 = std::slice::<impl [&TimeoutVote]>::to_vec(copy _3) => bb39;
bb18: switchInt(move _29) -> [0: bb19, otherwise: bb22];
bb19: _95 = no_retag copy (*_25); _33 = &TimeoutVote.epoch; _96 = no_retag copy (*_10); _34 = &TimeoutVote.epoch; _32 = <EpochId as PartialEq>::ne(move _33, move _34) => bb20;
bb20: switchInt(move _32) -> [0: bb21, otherwise: bb22];
bb21: _97 = no_retag copy (*_25); _36 = copy TimeoutVote.height; _98 = no_retag copy (*_10); _37 = copy TimeoutVote.height; _35 = @heightMismatch(move _36, move _37); switchInt(move _35) -> [0: bb23, otherwise: bb22];
bb22: _28 = const true; goto -> bb24;
bb23: _99 = no_retag copy (*_25); _38 = copy TimeoutVote.view; _100 = no_retag copy (*_10); _39 = copy TimeoutVote.view; _28 = @viewMismatch(move _38, move _39); goto -> bb24;
bb24: _40 = FormError::Mismatch; _27 = reject_if::<FormError>(move _28, move _40) => bb25;
bb25: _26 = <std::result::Result<(), FormError> as Try>::branch(move _27) => bb26;
bb26: _41 = discriminant(_26); switchInt(move _41) -> [0: bb27, 1: bb28, otherwise: bb4];
bb27: _47 = &_19; _101 = no_retag copy (*_25); _48 = copy TimeoutVote.signer; _46 = types::Bitmap::get(move _47, move _48) => bb29;
bb28: _42 = copy ((_26 as Break).0: std::result::Result<std::convert::Infallible, crypto::FormError>); _0 = <std::result::Result<TimeoutCert, FormError> as FromResidual<std::result::Result<Infallible, FormError>>>::from_residual(copy _42) => bb76;
bb29: switchInt(move _46) -> [0: bb30, otherwise: bb33];
bb30: _50 = &mut _19; _102 = no_retag copy (*_25); _51 = copy TimeoutVote.signer; _49 = types::Bitmap::set(move _50, move _51) => bb31;
bb31: switchInt(move _49) -> [0: bb33, otherwise: bb32];
bb32: _53 = &_19; _52 = types::Bitmap::is_well_formed(move _53, copy _2) => bb34;
bb33: _45 = const true; goto -> bb35;
bb34: _45 = Not(move _52); goto -> bb35;
bb35: _54 = FormError::BadSigner; _44 = reject_if::<FormError>(move _45, move _54) => bb36;
bb36: _43 = <std::result::Result<(), FormError> as Try>::branch(move _44) => bb37;
bb37: _55 = discriminant(_43); switchInt(move _55) -> [0: bb14, 1: bb38, otherwise: bb4];
bb38: _56 = copy ((_43 as Break).0: std::result::Result<std::convert::Infallible, crypto::FormError>); _0 = <std::result::Result<TimeoutCert, FormError> as FromResidual<std::result::Result<Infallible, FormError>>>::from_residual(copy _56) => bb77;
bb39: _60 = &mut _57; _59 = <@Vec<&TimeoutVote> as DerefMut>::deref_mut(move _60) => bb40;
bb40: _58 = std::slice::<impl [&TimeoutVote]>::sort_by::<{closure form_tc::{closure#0}}>(copy _59, const ZeroSized: {closure form_tc::{closure#0}}) => bb41;
bb41: _62 = &mut _57; _61 = @Vec::<&TimeoutVote>::truncate(move _62, copy _11) => bb42;
bb42: _66 = &_57; _65 = <@Vec<&TimeoutVote> as Deref>::deref(move _66) => bb43;
bb43: _64 = core::slice::<impl [&TimeoutVote]>::first(copy _65) => bb44;
bb44: _63 = @Option::<&&TimeoutVote>::and_then::<Qc, {closure form_tc::{closure#1}}>(move _64, const ZeroSized: {closure form_tc::{closure#1}}) => bb45;
bb45: _107 = const true; _69 = &mut _57; _68 = <@Vec<&TimeoutVote> as DerefMut>::deref_mut(move _69) => bb46;
bb46: _67 = std::slice::<impl [&TimeoutVote]>::sort_by_key::<u32, {closure form_tc::{closure#2}}>(copy _68, const ZeroSized: {closure form_tc::{closure#2}}) => bb47;
bb47: _74 = &_57; _73 = <@Vec<&TimeoutVote> as Deref>::deref(move _74) => bb48;
bb48: _72 = core::slice::<impl [&TimeoutVote]>::iter(copy _73) => bb49;
bb49: _71 = <std::slice::Iter<'_, &TimeoutVote> as Iterator>::map::<Signature, {closure form_tc::{closure#3}}>(move _72, const ZeroSized: {closure form_tc::{closure#3}}) => bb50;
bb50: _70 = <std::iter::Map<std::slice::Iter<'_, &TimeoutVote>, {closure form_tc::{closure#3}}> as Iterator>::collect::<@Vec<Signature>>(move _71) => bb51;
bb51: _103 = no_retag copy (*_10); _76 = copy TimeoutVote.instance; _104 = no_retag copy (*_10); _77 = copy TimeoutVote.epoch; _105 = no_retag copy (*_10); _78 = copy TimeoutVote.height; _106 = no_retag copy (*_10); _79 = copy TimeoutVote.view; _84 = &_57; _83 = <@Vec<&TimeoutVote> as Deref>::deref(move _84) => bb52;
bb52: _82 = core::slice::<impl [&TimeoutVote]>::iter(copy _83) => bb53;
bb53: _81 = <std::slice::Iter<'_, &TimeoutVote> as Iterator>::map::<TcEntry, {closure form_tc::{closure#4}}>(move _82, const ZeroSized: {closure form_tc::{closure#4}}) => bb54;
bb54: _80 = <std::iter::Map<std::slice::Iter<'_, &TimeoutVote>, {closure form_tc::{closure#4}}> as Iterator>::collect::<@Vec<TcEntry>>(move _81) => bb55;
bb55: _88 = &_70; _87 = <@Vec<Signature> as Deref>::deref(copy _88) => bb56;
bb56: _86 = aggregate_certificate(copy _1, copy _87) => bb57;
bb57: _85 = <std::result::Result<AggregateSignature, FormError> as Try>::branch(move _86) => bb58;
bb58: _89 = discriminant(_85); switchInt(move _89) -> [0: bb59, 1: bb60, otherwise: bb4];
bb59: _91 = copy ((_85 as Continue).0: types::AggregateSignature); _107 = const false; _92 = move _63; _75 = TimeoutCert { instance: move _76, epoch: move _77, height: move _78, view: move _79, entries: move _80, agg_sig: copy _91, high_pqc: move _92 }; _0 = std::result::Result::<TimeoutCert, FormError>::Ok(move _75); drop(_70) => bb62;
bb60: _90 = copy ((_85 as Break).0: std::result::Result<std::convert::Infallible, crypto::FormError>); _0 = <std::result::Result<TimeoutCert, FormError> as FromResidual<std::result::Result<Infallible, FormError>>>::from_residual(copy _90) => bb61;
bb61: drop(_80) => bb64;
bb62: _107 = const false; drop(_57) => bb63;
bb63: drop(_19) => bb68;
bb64: drop(_70) => bb65;
bb65: drop(_63) => bb66;
bb66: _107 = const false; drop(_57) => bb67;
bb67: drop(_19) => bb68;
bb68: return;
bb76: goto -> bb67;
bb77: goto -> bb67;""",
    'highFirst': """std::cmp::Ordering
bb0: _12 = no_retag copy (*_3); _6 = TimeoutVote::hq(copy _12) => bb1;
bb1: _5 = &_6; _13 = no_retag copy (*_2); _8 = TimeoutVote::hq(copy _13) => bb2;
bb2: _7 = &_8; _4 = <@Option<u64> as Ord>::cmp(move _5, copy _7) => bb3;
bb3: _14 = no_retag copy (*_2); _10 = &TimeoutVote.signer; _15 = no_retag copy (*_3); _11 = &TimeoutVote.signer; _9 = <u32 as Ord>::cmp(move _10, copy _11) => bb4;
bb4: _0 = std::cmp::Ordering::then(move _4, move _9) => bb5;
bb5: return;""",
    'highOf': """@Option<Qc>
bb0: _4 = no_retag copy (*_2); _3 = &TimeoutVote.high_pqc; _0 = <@Option<Qc> as Clone>::clone(move _3) => bb1;
bb1: return;""",
    'signerKey': """u32
bb0: _3 = no_retag copy (*_2); _0 = copy TimeoutVote.signer; return;""",
    'sigOf': """Signature
bb0: _3 = no_retag copy (*_2); _0 = copy TimeoutVote.sig; return;""",
    'entryOf': """TcEntry
bb0: _6 = no_retag copy (*_2); _3 = copy TimeoutVote.signer; _7 = no_retag copy (*_2); _4 = TimeoutVote::hq(copy _7) => bb1;
bb1: _8 = no_retag copy (*_2); _5 = copy TimeoutVote.loaded_since; _0 = TcEntry { signer: move _3, hq: move _4, loaded_since: move _5 }; return;""",
    'aggregateCertificate': """std::result::Result<AggregateSignature, FormError>
bb0: _3 = <dyn Crypto as Crypto>::aggregate(copy _1, copy _2) => bb1;
bb1: _4 = discriminant(_3); switchInt(move _4) -> [0: bb4, 1: bb3, otherwise: bb2];
bb2: unreachable;
bb3: _6 = copy ((_3 as Err).0: crypto::AggregationError); _7 = FormError::AggregationFailed(copy _6); _0 = std::result::Result::<AggregateSignature, FormError>::Err(move _7); goto -> bb5;
bb4: _5 = copy ((_3 as Ok).0: types::AggregateSignature); _0 = std::result::Result::<AggregateSignature, FormError>::Ok(copy _5); goto -> bb5;
bb5: return;""",
    'tryFormTc': """()
bb0: _44 = const false; _5 = &Core.high_tc; _4 = @Option::<TimeoutCert>::as_ref(move _5) => bb1;
bb1: _7 = &_2; _6 = {closure try_form_tc::{closure#0}} { view: move _7 }; _3 = @Option::<&TimeoutCert>::is_none_or::<{closure try_form_tc::{closure#0}}>(move _4, move _6) => bb2;
bb2: switchInt(move _3) -> [0: bb23, otherwise: bb3];
bb3: _13 = &Core.timeouts; _12 = <@Vec<@Option<TimeoutVote>> as Deref>::deref(move _13) => bb4;
bb4: _11 = core::slice::<impl [@Option<TimeoutVote>]>::iter(copy _12) => bb5;
bb5: _10 = <std::slice::Iter<'_, @Option<TimeoutVote>> as Iterator>::flatten(move _11) => bb6;
bb6: _15 = &_2; _14 = {closure try_form_tc::{closure#1}} { view: move _15 }; _9 = <Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>> as Iterator>::filter::<{closure try_form_tc::{closure#1}}>(move _10, move _14) => bb7;
bb7: _8 = <Filter<Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>>, {closure try_form_tc::{closure#1}}> as Iterator>::collect::<@Vec<&TimeoutVote>>(move _9) => bb8;
bb8: _18 = &_8; _17 = @Vec::<&TimeoutVote>::len(move _18) => bb9;
bb9: _20 = &(Core.cfg.1: types::Committee); _19 = Committee::q(move _20) => bb10;
bb10: _16 = @enough(move _17, move _19); switchInt(move _16) -> [0: bb22, otherwise: bb11];
bb11: _42 = no_retag copy Core.crypto; _45 = copy (_42.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _22 = &(*_45); _24 = &(*_1); _23 = Core::n(move _24) => bb12;
bb12: _26 = &_8; _25 = <@Vec<&TimeoutVote> as Deref>::deref(copy _26) => bb13;
bb13: _21 = form_tc(copy _22, move _23, copy _25) => bb14;
bb14: _28 = discriminant(_21); switchInt(move _28) -> [0: bb18, 1: bb16, otherwise: bb15];
bb15: unreachable;
bb16: _27 = discriminant(((_21 as Err).0: crypto::FormError)); switchInt(move _27) -> [4: bb17, otherwise: bb22];
bb17: _37 = copy ((((_21 as Err).0: crypto::FormError) as AggregationFailed).0: crypto::AggregationError); _40 = CertificateKind::Timeout; _41 = copy Core.height; _39 = LocalFault::AggregationFailed { kind: move _40, height: move _41, view: copy _2, error: copy _37 }; _38 = Core::local_fault(copy _1, move _39) => bb28;
bb18: _44 = const true; _29 = move ((_21 as Ok).0: message::TimeoutCert); _31 = &_29; _43 = no_retag copy Core.crypto; _46 = copy (_43.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _32 = &(*_46); _30 = TimeoutCert::digest(move _31, copy _32) => bb19;
bb19: _34 = &mut Core.cert_cache; _33 = CertCache::insert(move _34, copy _30) => bb20;
bb20: _44 = const false; _36 = move _29; _35 = timeout::<impl Core>::on_verified_tc(copy _1, move _36, const false) => bb21;
bb21: _44 = const false; goto -> bb22;
bb22: drop(_8) => bb23;
bb23: return;
bb28: goto -> bb22;""",
    'highTcBelow': """bool
bb0: _3 = copy TimeoutCert.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = @highTcBelow(move _3, move _4); return;""",
    'sameView': """bool
bb0: _5 = no_retag copy (*_2); _3 = copy TimeoutVote.view; _6 = no_retag copy ((*_1).0: &u64); _4 = copy (*_6); _0 = @sameView(move _3, move _4); return;""",
    'coreN': """usize
bb0: _2 = &(Core.cfg.1: types::Committee); _0 = Committee::n(move _2) => bb1;
bb1: return;""",
    'hq': """@Option<u64>
bb0: _3 = &TimeoutVote.high_pqc; _2 = @Option::<Qc>::as_ref(move _3) => bb1;
bb1: _0 = @Option::<&Qc>::map::<u64, {closure hq::{closure#0}}>(move _2, const ZeroSized: {closure hq::{closure#0}}) => bb2;
bb2: return;""",
    'hqView': """u64
bb0: _0 = copy Qc.view; return;""",
    'timeoutPreimage': """@Vec<u8>
bb0: _2 = &TimeoutVote.instance; _3 = &TimeoutVote.epoch; _4 = copy TimeoutVote.height; _5 = copy TimeoutVote.view; _6 = TimeoutVote::hq(copy _1) => bb1;
bb1: _0 = tmo_preimage(copy _2, copy _3, move _4, move _5, move _6) => bb2;
bb2: return;""",
    'timeoutLoadPreimage': """@Option<@Vec<u8>>
bb0: _2 = copy TimeoutVote.loaded_since; _3 = {closure load_preimage::{closure#0}} { self: copy _1 }; _0 = @Option::<u64>::map::<@Vec<u8>, {closure load_preimage::{closure#0}}>(move _2, move _3) => bb1;
bb1: return;""",
    'timeoutLoadBytes': """@Vec<u8>
bb0: _7 = no_retag copy (_1.0: &message::TimeoutVote); _3 = &TimeoutVote.instance; _8 = no_retag copy (_1.0: &message::TimeoutVote); _4 = &TimeoutVote.epoch; _9 = no_retag copy (_1.0: &message::TimeoutVote); _5 = copy TimeoutVote.height; _10 = no_retag copy (_1.0: &message::TimeoutVote); _6 = copy TimeoutVote.view; _0 = load_preimage(copy _3, copy _4, move _5, move _6, copy _2) => bb1;
bb1: return;""",
    'verifyTimeoutSignature': """std::result::Result<(), CertError>
bb0: _77 = const false; _5 = &TimeoutVote.instance; _6 = &TimeoutVote.epoch; _7 = copy TimeoutVote.signer; _4 = Verifier::<'_>::key(copy _1, copy _5, copy _6, move _7) => bb1;
bb1: _3 = <std::result::Result<&PublicKey, CertError> as Try>::branch(move _4) => bb2;
bb2: _8 = discriminant(_3); switchInt(move _8) -> [0: bb4, 1: bb5, otherwise: bb3];
bb3: unreachable;
bb4: _10 = copy ((_3 as Continue).0: &types::PublicKey); _15 = &TimeoutVote.loaded_since; _18 = copy TimeoutVote.view; _17 = @Option::<u64>::Some(move _18); _16 = &_17; _14 = <@Option<u64> as PartialOrd>::gt(move _15, move _16) => bb6;
bb5: _9 = copy ((_3 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _9) => bb46;
bb6: switchInt(move _14) -> [0: bb8, otherwise: bb7];
bb7: _13 = Not(const false); goto -> bb9;
bb8: _13 = const false; goto -> bb9;
bb9: _19 = CertError::HqAboveView; _12 = reject_if::<CertError>(move _13, move _19) => bb10;
bb10: _11 = <std::result::Result<(), CertError> as Try>::branch(move _12) => bb11;
bb11: _20 = discriminant(_11); switchInt(move _20) -> [0: bb12, 1: bb13, otherwise: bb3];
bb12: _22 = &TimeoutVote.high_pqc; _23 = discriminant((*_22)); switchInt(move _23) -> [1: bb14, 0: bb30, otherwise: bb3];
bb13: _21 = copy ((_11 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _21) => bb46;
bb14: _24 = &(((*_22) as Some).0: message::Qc); _29 = &Qc.kind; _30 = const crypto::Verifier::<'_>::verify_timeout_signature::promoted[0]; _28 = <VoteKind as PartialEq>::ne(move _29, move _30) => bb15;
bb15: switchInt(move _28) -> [0: bb16, otherwise: bb20];
bb16: _32 = &Qc.instance; _33 = &TimeoutVote.instance; _31 = <Hash32 as PartialEq>::ne(move _32, move _33) => bb17;
bb17: switchInt(move _31) -> [0: bb18, otherwise: bb20];
bb18: _35 = &Qc.epoch; _36 = &TimeoutVote.epoch; _34 = <EpochId as PartialEq>::ne(move _35, move _36) => bb19;
bb19: switchInt(move _34) -> [0: bb21, otherwise: bb20];
bb20: _27 = const true; goto -> bb22;
bb21: _37 = copy Qc.height; _38 = copy TimeoutVote.height; _27 = @carriedHeight(move _37, move _38); goto -> bb22;
bb22: _39 = CertError::HighQcMismatch; _26 = reject_if::<CertError>(move _27, move _39) => bb23;
bb23: _25 = <std::result::Result<(), CertError> as Try>::branch(move _26) => bb24;
bb24: _40 = discriminant(_25); switchInt(move _40) -> [0: bb25, 1: bb26, otherwise: bb3];
bb25: _45 = copy Qc.view; _46 = copy TimeoutVote.view; _44 = @carriedAbove(move _45, move _46); _47 = CertError::HqAboveView; _43 = reject_if::<CertError>(move _44, move _47) => bb27;
bb26: _41 = copy ((_25 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _41) => bb46;
bb27: _42 = <std::result::Result<(), CertError> as Try>::branch(move _43) => bb28;
bb28: _48 = discriminant(_42); switchInt(move _48) -> [0: bb30, 1: bb29, otherwise: bb3];
bb29: _49 = copy ((_42 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _49) => bb46;
bb30: _51 = TimeoutVote::load_preimage(copy _2) => bb31;
bb31: _52 = discriminant(_51); switchInt(move _52) -> [0: bb33, 1: bb32, otherwise: bb3];
bb32: _77 = const true; _57 = move ((_51 as Some).0: @Vec<u8>); _75 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _63 = Box::<[&PublicKey; 1]>::new_uninit() => bb37;
bb33: _76 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _55 = TimeoutVote::preimage(copy _2) => bb34;
bb34: _54 = &_55; _53 = <@Vec<u8> as Deref>::deref(copy _54) => bb35;
bb35: _56 = &TimeoutVote.sig; _50 = <dyn Crypto as Crypto>::verify(copy _76, copy _10, copy _53, copy _56) => bb36;
bb36: drop(_55) => bb44;
bb37: _78 = copy (_63.0: std::ptr::Unique<std::mem::MaybeUninit<[&types::PublicKey; 1]>>) as *const std::mem::MaybeUninit<[&types::PublicKey; 1]> (BoxDerefTransmute); _85 = copy _78 as *const () (PtrToPtr); _86 = copy _85 as usize (Transmute); _87 = Sub(const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _88 = BitAnd(copy _86, copy _87); _89 = Eq(copy _88, const 0_usize); assert(copy _89, "misaligned", const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::ALIGN, copy _86) success bb55;
bb38: _64 = TimeoutVote::preimage(copy _2) => bb39;
bb39: _61 = (move _62, move _64); _67 = Box::<[&PublicKey; 1]>::new_uninit() => bb40;
bb40: _79 = copy (_67.0: std::ptr::Unique<std::mem::MaybeUninit<[&types::PublicKey; 1]>>) as *const std::mem::MaybeUninit<[&types::PublicKey; 1]> (BoxDerefTransmute); _80 = copy _79 as *const () (PtrToPtr); _81 = copy _80 as usize (Transmute); _82 = Sub(const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _83 = BitAnd(copy _81, copy _82); _84 = Eq(copy _83, const 0_usize); assert(copy _84, "misaligned", const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::ALIGN, copy _81) success bb54;
bb41: _77 = const false; _68 = move _57; _65 = (move _66, move _68); _60 = [move _61, move _65]; _59 = &_60; _58 = copy _59 as &[(@Vec<&types::PublicKey>, @Vec<u8>)] (PointerCoercion(Unsize, Implicit)); _71 = copy (TimeoutVote.sig.0: [u8; 96]); _70 = AggregateSignature(move _71); _69 = &_70; _50 = <dyn Crypto as Crypto>::verify_aggregate_multi(copy _75, move _58, copy _69) => bb42;
bb42: drop(_60) => bb43;
bb43: _77 = const false; goto -> bb44;
bb44: _73 = copy _50; _72 = core::bool::<impl bool>::then_some::<()>(move _73, const ()) => bb45;
bb45: _74 = CertError::BadSignature; _0 = @Option::<()>::ok_or::<CertError>(move _72, move _74) => bb46;
bb46: return;
bb54: _96 = copy _79 as *const () (PtrToPtr); _97 = copy _96 as usize (Transmute); _98 = Ne(const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _99 = Eq(copy _97, const 0_usize); _100 = BitAnd(copy _99, copy _98); _101 = Not(copy _100); assert(copy _101, "null pointer dereference occurred") success bb57;
bb55: _90 = copy _78 as *const () (PtrToPtr); _91 = copy _90 as usize (Transmute); _92 = Ne(const <std::mem::MaybeUninit<[&types::PublicKey; 1]> as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _93 = Eq(copy _91, const 0_usize); _94 = BitAnd(copy _93, copy _92); _95 = Not(copy _94); assert(copy _95, "null pointer dereference occurred") success bb56;
bb56: ((((*_78).1: std::mem::ManuallyDrop<[&types::PublicKey; 1]>).0: std::mem::MaybeDangling<[&types::PublicKey; 1]>).0: [&types::PublicKey; 1]) = [copy _10]; _62 = std::boxed::box_assume_init_into_vec_unsafe::<&PublicKey, 1>(copy _63) => bb38;
bb57: ((((*_79).1: std::mem::ManuallyDrop<[&types::PublicKey; 1]>).0: std::mem::MaybeDangling<[&types::PublicKey; 1]>).0: [&types::PublicKey; 1]) = [copy _10]; _66 = std::boxed::box_assume_init_into_vec_unsafe::<&PublicKey, 1>(copy _67) => bb41;""",
    'verifyTimeout': """std::result::Result<(), CertError>
bb0: _4 = Verifier::<'_>::verify_timeout_signature(copy _1, copy _2) => bb1;
bb1: _3 = <std::result::Result<(), CertError> as Try>::branch(move _4) => bb2;
bb2: _5 = discriminant(_3); switchInt(move _5) -> [0: bb4, 1: bb5, otherwise: bb3];
bb3: unreachable;
bb4: _8 = &TimeoutVote.high_pqc; _7 = @Option::<Qc>::as_ref(move _8) => bb6;
bb5: _6 = copy ((_3 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _6) => bb7;
bb6: _9 = std::result::Result::<(), CertError>::Ok(const ()); _10 = {closure verify_timeout::{closure#0}} { self: copy _1 }; _0 = @Option::<&Qc>::map_or::<std::result::Result<(), CertError>, {closure verify_timeout::{closure#0}}>(move _7, move _9, move _10) => bb7;
bb7: return;""",
    'verifyTimeoutHigh': """std::result::Result<(), CertError>
bb0: _4 = no_retag copy (_1.0: &crypto::Verifier<'_>); _3 = Verifier::<'_>::verify_qc(copy _4, copy _2) => bb1;
bb1: _0 = std::result::Result::<(), CertError>::map_err::<CertError, {closure verify_timeout::{closure#0}::{closure#0}}>(move _3, const ZeroSized: {closure verify_timeout::{closure#0}::{closure#0}}) => bb2;
bb2: return;""",
    'highInvalid': """CertError
bb0: _0 = CertError::HighQcInvalid; return;""",
}

LEAN_OPS = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def render(ops):
    o = {name: LEAN_OPS.get(op, op) for name, op in ops.items()}
    return f"""-- Generated by scripts/formal/sumeragi_form_tc_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledTcVerifierProgram

/-! # Compiled local TC formation

The normal-return projection of the reviewed MIR of `form_tc` with its five closures and
`aggregate_certificate` (`crates/iroha_sumeragi/src/crypto.rs`), `Core::try_form_tc` with its
two closures (`machine/timeout.rs`) and `Core::n`, `TimeoutVote::hq`, `TimeoutVote::preimage`
and `TimeoutVote::load_preimage` (`message.rs`), and `Verifier::verify_timeout_signature` and
`Verifier::verify_timeout` with their closures (`crypto.rs`).

* `Bitmap::new`, `get`, `set` and `is_well_formed` are `CompiledPoolProgram.bitmapNew`,
  `bitmapGet`, `bitmapSet` and `bitmapWell` (lowered by `sumeragi_pool_mir.py`); a failed
  `set` (`false`, no write) is `none`.
* `sort_by` and `sort_by_key` are `List.mergeSort` with the closure's `≤`, `truncate` is
  `take`, `first` is `head?`; these collection semantics are trusted.
* The verdicts of `Crypto::verify`, `Crypto::verify_aggregate_multi` and `Crypto::aggregate`
  are the observations `verify`, `multi` and `aggregate` (`none`: `AggregationFailed`); the
  bytes of `tmo_preimage` are `tmo` and those of `load_preimage` are `loadBytes`. `vec![pk]`
  is `[pk]`; `Option<u64>`'s derived `>` puts `None` below every `Some`.

Read from the MIR: the size test `timeouts.len() {o['tooFew']} q` (`TooFew`), the mismatch
tests `height {o['heightMismatch']}` and `view {o['viewMismatch']}`, `same.len() {o['enough']} q`,
the `high_tc` test `tc.view {o['highTcBelow']} view`, the filter `t.view {o['sameView']} view`,
and in `verify_timeout_signature` the carried QC's kind `{o['timeoutKind']}`, height test
`{o['carriedHeight']}` and the `hq` test `qc.view {o['carriedAbove']} timeout.view` (`HqAboveView`); the
load range test `loaded_since > Some(view)` (`HqAboveView`, §2.1) is pinned. -/
namespace Sumeragi.CompiledFormTcProgram

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledPoolProgram

/-- `TimeoutVote {{ instance, epoch, height, view, high_pqc, signer, sig, loaded_since }}`. -/
structure TimeoutVote where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  height : UInt64
  view : UInt64
  highPqc : Option Qc
  signer : Nat
  sig : Nat
  loadedSince : Option UInt64
  deriving DecidableEq

/-- `TimeoutVote::hq`: the view of the carried `PrepareQC`. -/
def hq (t : TimeoutVote) : Option UInt64 := t.highPqc.map (fun qc => qc.fields.view)

/-- `TimeoutVote::preimage`: `tmo_preimage(instance, epoch, height, view, hq)`. -/
def preimage (tmo : TmoArgs → List UInt8) (t : TimeoutVote) : List UInt8 :=
  tmo ⟨t.instanceId, t.epoch, t.epochContext, t.height, t.view, hq t⟩

/-- `TimeoutVote::load_preimage`: `load_preimage(instance, epoch, height, view, since)` of the
signed load attestation, if any (§2.1). -/
def loadPreimage (t : TimeoutVote) : Option (List UInt8) :=
  t.loadedSince.map fun s => loadBytes ⟨t.instanceId, t.epoch, t.epochContext, t.height, t.view, s⟩

/-- `Crypto::verify(pk, msg, sig)`. -/
abbrev Verify := Nat → List UInt8 → Nat → Bool

/-- The signature check of `verify_timeout_signature`: `Crypto::verify` on the timeout preimage,
or, with a load attestation, `Crypto::verify_aggregate_multi` on the timeout and load preimages,
each under the signer's key alone. -/
def sigOk (verify : Verify) (multi : MultiAggregate) (tmo : TmoArgs → List UInt8) (pk : Nat)
    (t : TimeoutVote) : Bool :=
  match loadPreimage t with
  | none => verify pk (preimage tmo t) t.sig
  | some load => multi [([pk], preimage tmo t), ([pk], load)] t.sig

/-- The carried-QC checks of `verify_timeout_signature`. -/
def carriedCheck (t : TimeoutVote) : Except CertError Unit :=
  match t.highPqc with
  | none => .ok ()
  | some qc =>
    if qc.fields.kind ≠ {o['timeoutKind']} ∨ qc.fields.instanceId ≠ t.instanceId ∨
        epochEq qc.fields.epoch qc.fields.epochContext t.epoch t.epochContext = false ∨
        qc.fields.height {o['carriedHeight']} t.height then .error .highQcMismatch
    else if qc.fields.view {o['carriedAbove']} t.view then .error .hqAboveView
    else .ok ()

/-- `Verifier::verify_timeout_signature`. -/
def verifyTimeoutSignature (v : Verifier) (verify : Verify) (multi : MultiAggregate)
    (tmo : TmoArgs → List UInt8) (t : TimeoutVote) : Except CertError Unit :=
  match key v t.instanceId t.epoch t.epochContext t.signer with
  | .error e => .error e
  | .ok pk =>
    if t.loadedSince.any (fun s => decide (s > t.view)) then .error .hqAboveView
    else match carriedCheck t with
    | .error e => .error e
    | .ok () => if sigOk verify multi tmo pk t then .ok () else .error .badSignature

/-- `Verifier::verify_timeout`. -/
def verifyTimeout (v : Verifier) (agg : Aggregate) (verify : Verify) (multi : MultiAggregate)
    (tmo : TmoArgs → List UInt8) (t : TimeoutVote) : Except CertError Unit :=
  match verifyTimeoutSignature v verify multi tmo t with
  | .error e => .error e
  | .ok () =>
    match t.highPqc with
    | none => .ok ()
    | some qc =>
      match verifyQc v agg qc with
      | .ok () => .ok ()
      | .error _ => .error .highQcInvalid

/-- The `seen` loop of `form_tc` on the raw bitmap: the mismatch test against the first
timeout, then `seen.get(signer) || !seen.set(signer) || !seen.is_well_formed(n)`. -/
def seenRows (n : Nat) (first : TimeoutVote) : List UInt8 → List TimeoutVote → Bool
  | _, [] => true
  | bs, t :: rest =>
    if t.instanceId ≠ first.instanceId ∨
        epochEq t.epoch t.epochContext first.epoch first.epochContext = false ∨
        t.height {o['heightMismatch']} first.height ∨ t.view {o['viewMismatch']} first.view then false
    else if bitmapGet bs t.signer then false
    else match bitmapSet bs t.signer with
      | none => false
      | some out => if bitmapWell n out then seenRows n first out rest else false

/-- The SR11 order: `b.hq().cmp(&a.hq()).then(a.signer.cmp(&b.signer))` is not `Greater`. -/
def highFirst (a b : TimeoutVote) : Bool :=
  hqLt (hq b) (hq a) || (hq b == hq a && decide (a.signer ≤ b.signer))

/-- `form_tc(n, timeouts)`. -/
def formTc (n : Nat) (aggregate : List Nat → Option Nat) (timeouts : List TimeoutVote) :
    Option CompiledTcVerifierProgram.TimeoutCert :=
  match timeouts with
  | [] => none
  | first :: _ =>
    if timeouts.length {o['tooFew']} committeeQ n then none
    else if !seenRows n first (bitmapNew n) timeouts then none
    else
      let chosen := (timeouts.mergeSort highFirst).take (committeeQ n)
      let high := chosen.head?.bind TimeoutVote.highPqc
      let ordered := chosen.mergeSort (fun a b => decide (a.signer ≤ b.signer))
      match aggregate (ordered.map TimeoutVote.sig) with
      | none => none
      | some sig => some ⟨first.instanceId, first.epoch, first.epochContext, first.height, first.view,
          ordered.map (fun t => ⟨t.signer, hq t, t.loadedSince⟩), sig, high⟩

/-- The timeouts `try_form_tc(view)` passes to `form_tc`. -/
def sameView (timeouts : List (Option TimeoutVote)) (view : UInt64) : List TimeoutVote :=
  (timeouts.filterMap id).filter (fun t => decide (t.view {o['sameView']} view))

/-- `Core::try_form_tc(view)`: the TC it forms, inserts into the certificate cache and passes to
`on_verified_tc(tc, false)`, if any. `members` are `cfg.committee`'s keys (`Core::n` is their
number), `highTc` is the view of `high_tc`. -/
def tryFormTc (members : List Nat) (aggregate : List Nat → Option Nat) (highTc : Option UInt64)
    (timeouts : List (Option TimeoutVote)) (view : UInt64) : Option CompiledTcVerifierProgram.TimeoutCert :=
  if highTc.all (fun w => decide (w {o['highTcBelow']} view)) then
    if (sameView timeouts view).length {o['enough']} committeeQ members.length then
      formTc members.length aggregate (sameView timeouts view)
    else none
  else none

end Sumeragi.CompiledFormTcProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, EXPECTED, "form_tc")
    return render(ops)


def main(argv=None):
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path, help="use retained reducer library MIR")
    args = parser.parse_args(argv)
    try:
        source = args.mir.read_text(encoding="utf-8") if args.mir else reader.compile_mir()
        expected = generate(source)
        previous = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else None
        if args.write:
            if expected != previous:
                OUTPUT.write_text(expected, encoding="utf-8")
        elif expected != previous:
            raise Unsupported(f"generated {OUTPUT.name} differs")
    except Unsupported as error:
        print(error)
        return 1
    print("compiled TC formation matches reducer MIR")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
