#!/usr/bin/env python3
"""Compile the reducer's certificate verifier (`crypto.rs` `Verifier`) from the pinned rustc MIR.

`Verifier::verify_qc` and `Verifier::verify_tc_inner` decide which certificates the
Core accepts on a cache miss. This translator reads the complete normal basic
blocks of

* `Verifier::verify_qc`, `Verifier::key`, `Verifier::verify_commit_qc` and its
  header closure, the promoted `VoteKind::Commit` it compares against;
* `Verifier::verify_tc`, `Verifier::verify_tc_with_verified_high_qc`,
  `Verifier::verify_tc_inner`, its three closures and its promoted
  `VoteKind::Prepare`, and `TimeoutCert::max_hq` with its closure;
* the helpers they call: `reject_if`, `Qc::preimage` (which passes the seven
  signed fields to `vote_preimage`), `Committee::q`, `quorum`,
  `fault_threshold` (their runtime bodies), and the derived `PartialEq` of
  `EpochId`, `Hash32` and `VoteKind`;

and checks them against reviewed templates. It also requires the normal MIR of
`Committee::keys_of`, `Committee::n`, `Committee::get`, `Bitmap::is_well_formed`,
`Bitmap::ones`, their closures and both index conversions to match the reviewed
programs of `sumeragi_signer_keys_mir.py`, whose Lean program
(`CompiledSignerKeys.keysOf`) the generated verifier calls; `vote_preimage`
itself is checked by `sumeragi_pool_mir.py` (`CompiledPoolProgram.voteBytes`).

The comparisons that decide the result (the exact-quorum tests of both
verifiers, the entry order test, the `hq > view` test, the high-QC height and
view tests, the header height test) and the two promoted `VoteKind` constants
are read from the MIR and written into the generated Lean. Every other
instruction, block, terminator and call must match its template exactly: a
changed, added, dropped or reordered statement fails with `Unsupported`. The
mutation constants (`MS12`, `MS14`, `MS39`, `MS40`) appear as `Not(const false)`
or as the absence of a `saturating_sub` call and are part of the templates.

Debug-scope and storage markers are skipped. Cleanup blocks and unwind edges
are not interpreted: the results concern normal returns. The results of the
`Crypto` trait object's `verify_aggregate`, `verify_aggregate_multi` and of
`BlockHeader::hash`, and the bytes of `tmo_preimage`, are observations: the
generated program takes them as parameters.

The printed MIR of `verify_commit_qc` constructs its header closure with the
operands `{ self: copy _11, qc: copy _12 }` (the crypto backend and the
verifier's epoch) although the closure body reads three captures; its debug
information names the third `qc` (`*(_1.2: &Qc)`), the certificate argument.
The template pins this printed form; the Lean program reads the certificate's
height and block hash there.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_signer_keys_mir as signer_keys  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledVerifierProgram.lean"
TC_OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledTcVerifierProgram.lean"
SRC = "crates/iroha_sumeragi/src/"
CRYPTO = SRC + "crypto.rs"
MESSAGE = SRC + "message.rs"
TYPES = SRC + "types.rs"
# Structs whose field projections are spelled `Struct.field`; `EpochId::eq` keeps raw projections.
STRUCTS = ("Qc", "TimeoutCert", "TcEntry", "BlockHeader")


def require(test, detail):
    if not test:
        raise Unsupported(f"verifier MIR: {detail}")


QC_PROGRAMS = {
    "verifyQc": (CRYPTO, "verify_qc", "_1: &Verifier<'_>, _2: &Qc"),
    "key": (CRYPTO, "key", "_1: &Verifier<'_>, _2: &Hash32, _3: &EpochId, _4: u32"),
    "verifyCommitQc": (CRYPTO, "verify_commit_qc",
                       "_1: &Verifier<'_>, _2: &Qc, _3: std::option::Option<&BlockHeader>"),
    "headerOk": (CRYPTO, "verify_commit_qc::{closure#0}", None),
    "qcPreimage": (MESSAGE, "preimage", "_1: &Qc"),
    "committeeQ": (TYPES, "q", "_1: &Committee"),
    "hashEq": (TYPES, "eq", "_1: &Hash32, _2: &Hash32"),
    "kindEq": (MESSAGE, "eq", "_1: &VoteKind, _2: &VoteKind"),
}
RAW_PROGRAMS = {
    "epochEq": (TYPES, "eq", "_1: &EpochId, _2: &EpochId"),
}
FREE_PROGRAMS = {
    "quorum": ("quorum", "_1: usize"),
    "faultThreshold": ("fault_threshold", "_1: usize"),
    "rejectIf": ("reject_if", "_1: bool, _2: E"),
}
TC_PROGRAMS = {
    "verifyTc": (CRYPTO, "verify_tc", "_1: &Verifier<'_>, _2: &TimeoutCert"),
    "verifyTcHigh": (CRYPTO, "verify_tc_with_verified_high_qc", "_1: &Verifier<'_>, _2: &TimeoutCert"),
    "verifyTcInner": (CRYPTO, "verify_tc_inner", "_1: &Verifier<'_>, _2: &TimeoutCert, _3: bool"),
    "unordered": (CRYPTO, "verify_tc_inner::{closure#0}", None),
    "hqAbove": (CRYPTO, "verify_tc_inner::{closure#1}", None),
    "group": (CRYPTO, "verify_tc_inner::{closure#2}", None),
    "maxHq": (MESSAGE, "max_hq", "_1: &TimeoutCert"),
    "maxHqEntry": (MESSAGE, "max_hq::{closure#0}", None),
}
PROMOTED = {"commitKind": ("verify_commit_qc", 0), "prepareKind": ("verify_tc_inner", 0)}
# The programs of `sumeragi_signer_keys_mir.py` that `CompiledSignerKeys.keysOf` stands for.
SIGNER_KEYS = ("keys_of", "n", "get", "well_formed", "ones", "usize_of", "index_of",
               "member", "byte", "bit", "index")
LAYOUTS = {
    "Verifier::<'_>": {"crypto": 0, "instance": 1, "epoch": 2, "committee": 3},
    "EpochId": {"epoch": 0, "context": 1},
    "Committee": {"members": 0},
}

OPERATORS = {
    # name: (program, pattern with one group, allowed operators)
    "qcFew": ("verifyQc", r"_33 = (Lt|Le|Gt|Ge)\(move _34, copy _30\)", ("Lt", "Le", "Gt", "Ge")),
    "qcMany": ("verifyQc", r"_42 = (Gt|Ge|Lt|Le)\(move _43, move _45\)", ("Gt", "Ge", "Lt", "Le")),
    "headerHeight": ("headerOk", r"_5 = (Eq|Ne)\(move _6, move _7\)", ("Eq", "Ne")),
    "tcFew": ("verifyTcInner", r"_24 = (Lt|Le|Gt|Ge)\(move _25, move _27\)", ("Lt", "Le", "Gt", "Ge")),
    "tcMany": ("verifyTcInner", r"_34 = (Gt|Ge|Lt|Le)\(move _35, move _37\)", ("Gt", "Ge", "Lt", "Le")),
    "highHeight": ("verifyTcInner", r"_113 = (Ne|Eq)\(move _114, move _115\)", ("Ne", "Eq")),
    "highView": ("verifyTcInner", r"_116 = (Ne|Eq)\(move _117, copy _99\)", ("Ne", "Eq")),
    "unordered": ("unordered", r"_0 = (Le|Lt|Ge|Gt)\(move _3, copy _2\)", ("Le", "Lt", "Ge", "Gt")),
    "hqAbove": ("hqAbove", r"_0 = (Gt|Ge|Lt|Le)\(copy _2, move _3\)", ("Gt", "Ge", "Lt", "Le")),
}
KINDS = {"VoteKind::Prepare": ".prepare", "VoteKind::Commit": ".commit"}


def _runtime_free(mir, name, params):
    """The runtime body of a free function (rustc also prints a CTFE body of a `const fn`)."""
    hits = [m for m in re.finditer(r"^fn " + re.escape(name) + r"\(" + re.escape(params) + r"\) -> (.+) \{$",
                                   mir, re.M)
            if not mir.endswith("// MIR FOR CTFE\n", 0, m.start())]
    require(len(hits) == 1, f"expected one runtime fn {name}")
    end = mir.find("\n}\n", hits[0].end())
    require(end >= 0, f"unterminated {name}")
    return common.normalize(mir, params, hits[0][1], mir[hits[0].end():end + 2], name, STRUCTS)


def _layouts(mir):
    for typ, expected in LAYOUTS.items():
        require(reader.fields(mir, typ) == expected, f"changed {typ} field layout")


def _kind(mir, owner, index):
    text = common.promoted(mir, owner, index)
    m = re.fullmatch(r"&VoteKind: _1 = (VoteKind::\w+); _0 = &_1; return;", text)
    require(m and m[1] in KINDS, f"promoted {owner}[{index}]")
    return KINDS[m[1]]


def programs(mir):
    _layouts(mir)
    out = {}
    for alias, (path, name, params) in {**QC_PROGRAMS, **TC_PROGRAMS}.items():
        out[alias] = common.program(mir, path, name, params, STRUCTS)
    for alias, (path, name, params) in RAW_PROGRAMS.items():
        out[alias] = common.program(mir, path, name, params, ())
    for alias, (name, params) in FREE_PROGRAMS.items():
        out[alias] = _runtime_free(mir, name, params)
    return out


def extracted(mir):
    """The programs with each deciding comparison replaced by its `@name`, and the constants."""
    actual = programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = common.extract(actual[owner], pattern, name, choices)
    for name, (owner, index) in PROMOTED.items():
        ops[name] = _kind(mir, owner, index)
    keys = signer_keys.programs(mir)
    for name in SIGNER_KEYS:
        require(keys[name] == signer_keys.EXPECTED[name], f"unreviewed signer-key MIR: {name}")
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison read from the MIR (OPERATORS).
EXPECTED = {
    'verifyQc': """std::result::Result<(), CertError>
bb0: _7 = &Qc.instance; _6 = &_7; _8 = &((*_1).1: &types::Hash32); _5 = <&Hash32 as PartialEq>::ne(move _6, move _8) => bb1;
bb1: _9 = CertError::WrongInstance; _4 = reject_if::<CertError>(move _5, move _9) => bb2;
bb2: _3 = <std::result::Result<(), CertError> as Try>::branch(move _4) => bb3;
bb3: _10 = discriminant(_3); switchInt(move _10) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _16 = &Qc.epoch; _15 = &_16; _17 = &((*_1).2: &types::EpochId); _14 = <&EpochId as PartialEq>::ne(move _15, move _17) => bb7;
bb6: _11 = copy ((_3 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _11) => bb40;
bb7: _18 = CertError::WrongEpoch; _13 = reject_if::<CertError>(move _14, move _18) => bb8;
bb8: _12 = <std::result::Result<(), CertError> as Try>::branch(move _13) => bb9;
bb9: _19 = discriminant(_12); switchInt(move _19) -> [0: bb10, 1: bb11, otherwise: bb4];
bb10: _58 = no_retag copy ((*_1).3: &types::Committee); _25 = &Qc.signers; _24 = Committee::keys_of(copy _58, copy _25) => bb12;
bb11: _20 = copy ((_12 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _20) => bb40;
bb12: _26 = CertError::MalformedBitmap; _23 = @Option::<@Vec<&PublicKey>>::ok_or::<CertError>(move _24, move _26) => bb13;
bb13: _22 = <std::result::Result<@Vec<&PublicKey>, CertError> as Try>::branch(move _23) => bb14;
bb14: _27 = discriminant(_22); switchInt(move _27) -> [0: bb15, 1: bb16, otherwise: bb4];
bb15: _29 = move ((_22 as Continue).0: @Vec<&types::PublicKey>); _21 = move _29; _59 = no_retag copy ((*_1).3: &types::Committee); _30 = Committee::q(copy _59) => bb17;
bb16: _28 = copy ((_22 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _28) => bb40;
bb17: _35 = &_21; _34 = @Vec::<&PublicKey>::len(move _35) => bb18;
bb18: _33 = @qcFew(move _34, copy _30); _36 = CertError::TooFewSigners; _32 = reject_if::<CertError>(move _33, move _36) => bb19;
bb19: _31 = <std::result::Result<(), CertError> as Try>::branch(move _32) => bb20;
bb20: _37 = discriminant(_31); switchInt(move _37) -> [0: bb21, 1: bb22, otherwise: bb4];
bb21: _44 = &_21; _43 = @Vec::<&PublicKey>::len(move _44) => bb23;
bb22: _38 = copy ((_31 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _38) => bb44;
bb23: _60 = no_retag copy ((*_1).3: &types::Committee); _45 = Committee::q(copy _60) => bb24;
bb24: _42 = @qcMany(move _43, move _45); switchInt(move _42) -> [0: bb26, otherwise: bb25];
bb25: _41 = Not(const false); goto -> bb27;
bb26: _41 = const false; goto -> bb27;
bb27: _46 = CertError::TooManySigners; _40 = reject_if::<CertError>(move _41, move _46) => bb28;
bb28: _39 = <std::result::Result<(), CertError> as Try>::branch(move _40) => bb29;
bb29: _47 = discriminant(_39); switchInt(move _47) -> [0: bb30, 1: bb31, otherwise: bb4];
bb30: _61 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _52 = &_21; _51 = <@Vec<&PublicKey> as Deref>::deref(copy _52) => bb32;
bb31: _48 = copy ((_39 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _48) => bb45;
bb32: _55 = Qc::preimage(copy _2) => bb33;
bb33: _54 = &_55; _53 = <@Vec<u8> as Deref>::deref(copy _54) => bb34;
bb34: _56 = &Qc.agg_sig; _50 = <dyn Crypto as Crypto>::verify_aggregate(copy _61, copy _51, copy _53, copy _56) => bb35;
bb35: _49 = core::bool::<impl bool>::then_some::<()>(move _50, const ()) => bb36;
bb36: _57 = CertError::BadSignature; _0 = @Option::<()>::ok_or::<CertError>(move _49, move _57) => bb37;
bb37: drop(_55) => bb38;
bb38: drop(_21) => bb40;
bb39: drop(_21) => bb40;
bb40: return;
bb44: goto -> bb39;
bb45: goto -> bb39;""",
    'key': """std::result::Result<&PublicKey, CertError>
bb0: _8 = &_2; _9 = &((*_1).1: &types::Hash32); _7 = <&Hash32 as PartialEq>::ne(move _8, move _9) => bb1;
bb1: _10 = CertError::WrongInstance; _6 = reject_if::<CertError>(move _7, move _10) => bb2;
bb2: _5 = <std::result::Result<(), CertError> as Try>::branch(move _6) => bb3;
bb3: _11 = discriminant(_5); switchInt(move _11) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _16 = &_3; _17 = &((*_1).2: &types::EpochId); _15 = <&EpochId as PartialEq>::ne(move _16, move _17) => bb7;
bb6: _12 = copy ((_5 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<&PublicKey, CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _12) => bb13;
bb7: _18 = CertError::WrongEpoch; _14 = reject_if::<CertError>(move _15, move _18) => bb8;
bb8: _13 = <std::result::Result<(), CertError> as Try>::branch(move _14) => bb9;
bb9: _19 = discriminant(_13); switchInt(move _19) -> [0: bb10, 1: bb11, otherwise: bb4];
bb10: _23 = no_retag copy ((*_1).3: &types::Committee); _21 = Committee::get(copy _23, copy _4) => bb12;
bb11: _20 = copy ((_13 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<&PublicKey, CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _20) => bb13;
bb12: _22 = CertError::SignerOutOfRange; _0 = @Option::<&PublicKey>::ok_or::<CertError>(move _21, move _22) => bb13;
bb13: return;""",
    'verifyCommitQc': """bool
bb0: _11 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _12 = no_retag copy ((*_1).2: &types::EpochId); _5 = {closure verify_commit_qc::{closure#0}} { self: copy _11, qc: copy _12 }; _4 = @Option::<&BlockHeader>::is_none_or::<{closure verify_commit_qc::{closure#0}}>(copy _3, move _5) => bb1;
bb1: _7 = &Qc.kind; _8 = const crypto::Verifier::<'_>::verify_commit_qc::promoted[0]; _6 = <VoteKind as PartialEq>::eq(move _7, move _8) => bb2;
bb2: switchInt(move _6) -> [0: bb5, otherwise: bb3];
bb3: switchInt(copy _4) -> [0: bb5, otherwise: bb4];
bb4: _10 = Verifier::<'_>::verify_qc(copy _1, copy _2) => bb6;
bb5: _0 = const false; goto -> bb7;
bb6: _9 = &_10; _0 = std::result::Result::<(), CertError>::is_ok(move _9) => bb7;
bb7: return;""",
    'headerOk': """bool
bb0: _4 = &BlockHeader.epoch; _11 = no_retag copy (_1.1: &types::EpochId); _3 = <EpochId as PartialEq>::eq(move _4, copy _11) => bb1;
bb1: switchInt(move _3) -> [0: bb4, otherwise: bb2];
bb2: _6 = copy BlockHeader.height; _12 = no_retag copy (_1.2: &message::Qc); _7 = copy Qc.height; _5 = @headerHeight(move _6, move _7); switchInt(move _5) -> [0: bb4, otherwise: bb3];
bb3: _13 = no_retag copy (_1.0: &dyn crypto::Crypto); _9 = BlockHeader::hash(copy _2, copy _13) => bb5;
bb4: _0 = const false; goto -> bb6;
bb5: _8 = &_9; _14 = no_retag copy (_1.2: &message::Qc); _10 = &Qc.block_hash; _0 = <Hash32 as PartialEq>::eq(move _8, move _10) => bb6;
bb6: return;""",
    'qcPreimage': """@Vec<u8>
bb0: _2 = copy Qc.kind; _3 = &Qc.instance; _4 = &Qc.epoch; _5 = copy Qc.height; _6 = copy Qc.view; _7 = &Qc.block_hash; _8 = &Qc.result; _0 = vote_preimage(move _2, copy _3, copy _4, move _5, move _6, copy _7, copy _8) => bb1;
bb1: return;""",
    'committeeQ': """usize
bb0: _2 = Committee::n(copy _1) => bb1;
bb1: _0 = quorum(move _2) => bb2;
bb2: return;""",
    'hashEq': """bool
bb0: _3 = &((*_1).0: [u8; 32]); _4 = &((*_2).0: [u8; 32]); _0 = <[u8; 32] as PartialEq>::eq(move _3, move _4) => bb1;
bb1: return;""",
    'kindEq': """bool
bb0: _3 = discriminant((*_1)); _4 = discriminant((*_2)); _0 = Eq(copy _3, copy _4); return;""",
    'verifyTc': """std::result::Result<(), CertError>
bb0: _0 = Verifier::<'_>::verify_tc_inner(copy _1, copy _2, const true) => bb1;
bb1: return;""",
    'verifyTcHigh': """std::result::Result<(), CertError>
bb0: _0 = Verifier::<'_>::verify_tc_inner(copy _1, copy _2, const false) => bb1;
bb1: return;""",
    'verifyTcInner': """std::result::Result<(), CertError>
bb0: _149 = const false; _8 = &TimeoutCert.instance; _7 = &_8; _9 = &((*_1).1: &types::Hash32); _6 = <&Hash32 as PartialEq>::ne(move _7, move _9) => bb1;
bb1: _10 = CertError::WrongInstance; _5 = reject_if::<CertError>(move _6, move _10) => bb2;
bb2: _4 = <std::result::Result<(), CertError> as Try>::branch(move _5) => bb3;
bb3: _11 = discriminant(_4); switchInt(move _11) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _17 = &TimeoutCert.epoch; _16 = &_17; _18 = &((*_1).2: &types::EpochId); _15 = <&EpochId as PartialEq>::ne(move _16, move _18) => bb7;
bb6: _12 = copy ((_4 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _12) => bb98;
bb7: _19 = CertError::WrongEpoch; _14 = reject_if::<CertError>(move _15, move _19) => bb8;
bb8: _13 = <std::result::Result<(), CertError> as Try>::branch(move _14) => bb9;
bb9: _20 = discriminant(_13); switchInt(move _20) -> [0: bb10, 1: bb11, otherwise: bb4];
bb10: _26 = &TimeoutCert.entries; _25 = @Vec::<TcEntry>::len(move _26) => bb12;
bb11: _21 = copy ((_13 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _21) => bb98;
bb12: _141 = no_retag copy ((*_1).3: &types::Committee); _27 = Committee::q(copy _141) => bb13;
bb13: _24 = @tcFew(move _25, move _27); _28 = CertError::TooFewSigners; _23 = reject_if::<CertError>(move _24, move _28) => bb14;
bb14: _22 = <std::result::Result<(), CertError> as Try>::branch(move _23) => bb15;
bb15: _29 = discriminant(_22); switchInt(move _29) -> [0: bb16, 1: bb17, otherwise: bb4];
bb16: _36 = &TimeoutCert.entries; _35 = @Vec::<TcEntry>::len(move _36) => bb18;
bb17: _30 = copy ((_22 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _30) => bb98;
bb18: _142 = no_retag copy ((*_1).3: &types::Committee); _37 = Committee::q(copy _142) => bb19;
bb19: _34 = @tcMany(move _35, move _37); switchInt(move _34) -> [0: bb21, otherwise: bb20];
bb20: _33 = Not(const false); goto -> bb22;
bb21: _33 = const false; goto -> bb22;
bb22: _38 = CertError::TooManySigners; _32 = reject_if::<CertError>(move _33, move _38) => bb23;
bb23: _31 = <std::result::Result<(), CertError> as Try>::branch(move _32) => bb24;
bb24: _39 = discriminant(_31); switchInt(move _39) -> [0: bb25, 1: bb26, otherwise: bb4];
bb25: _149 = const true; _41 = BTreeMap::<(@Option<u64>, &[u8]), @Vec<&PublicKey>>::new() => bb27;
bb26: _40 = copy ((_31 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _40) => bb98;
bb27: _42 = @Option::<u32>::None; _44 = &TimeoutCert.entries; _43 = <&@Vec<TcEntry> as IntoIterator>::into_iter(move _44) => bb28;
bb28: _45 = move _43; goto -> bb29;
bb29: _47 = &mut _45; _46 = <std::slice::Iter<'_, TcEntry> as Iterator>::next(copy _47) => bb30;
bb30: _48 = discriminant(_46); switchInt(move _48) -> [0: bb32, 1: bb31, otherwise: bb4];
bb31: _49 = copy ((_46 as Some).0: &message::TcEntry); _53 = copy _42; _54 = {closure verify_tc_inner::{closure#0}} { entry: copy _49 }; _52 = @Option::<u32>::is_some_and::<{closure verify_tc_inner::{closure#0}}>(move _53, move _54) => bb33;
bb32: _94 = TimeoutCert::max_hq(copy _2) => bb60;
bb33: _55 = CertError::UnorderedEntries; _51 = reject_if::<CertError>(move _52, move _55) => bb34;
bb34: _50 = <std::result::Result<(), CertError> as Try>::branch(move _51) => bb35;
bb35: _56 = discriminant(_50); switchInt(move _56) -> [0: bb36, 1: bb37, otherwise: bb4];
bb36: _59 = copy TcEntry.signer; _58 = @Option::<u32>::Some(move _59); _42 = move _58; _143 = no_retag copy ((*_1).3: &types::Committee); _63 = copy TcEntry.signer; _62 = Committee::get(copy _143, move _63) => bb38;
bb37: _57 = copy ((_50 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _57) => bb103;
bb38: _64 = CertError::SignerOutOfRange; _61 = @Option::<&PublicKey>::ok_or::<CertError>(move _62, move _64) => bb39;
bb39: _60 = <std::result::Result<&PublicKey, CertError> as Try>::branch(move _61) => bb40;
bb40: _65 = discriminant(_60); switchInt(move _65) -> [0: bb41, 1: bb42, otherwise: bb4];
bb41: _67 = copy ((_60 as Continue).0: &types::PublicKey); _71 = copy TcEntry.hq; _72 = {closure verify_tc_inner::{closure#1}} { tc: copy _2 }; _70 = @Option::<u64>::is_some_and::<{closure verify_tc_inner::{closure#1}}>(move _71, move _72) => bb43;
bb42: _66 = copy ((_60 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _66) => bb104;
bb43: _73 = CertError::HqAboveView; _69 = reject_if::<CertError>(move _70, move _73) => bb44;
bb44: _68 = <std::result::Result<(), CertError> as Try>::branch(move _69) => bb45;
bb45: _74 = discriminant(_68); switchInt(move _74) -> [0: bb46, 1: bb47, otherwise: bb4];
bb46: _80 = &TcEntry.load; _144 = no_retag copy ((*_1).3: &types::Committee); _81 = Committee::n(copy _144) => bb48;
bb47: _75 = copy ((_68 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _75) => bb105;
bb48: _79 = types::Bitmap::is_well_formed(move _80, move _81) => bb49;
bb49: switchInt(move _79) -> [0: bb51, otherwise: bb50];
bb50: _78 = const false; goto -> bb52;
bb51: _78 = Not(const false); goto -> bb52;
bb52: _82 = CertError::MalformedBitmap; _77 = reject_if::<CertError>(move _78, move _82) => bb53;
bb53: _76 = <std::result::Result<(), CertError> as Try>::branch(move _77) => bb54;
bb54: _83 = discriminant(_76); switchInt(move _83) -> [0: bb55, 1: bb56, otherwise: bb4];
bb55: _86 = copy TcEntry.hq; _88 = &TcEntry.load; _87 = types::Bitmap::as_bytes(move _88) => bb57;
bb56: _84 = copy ((_76 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _84) => bb106;
bb57: _85 = (move _86, move _87); _92 = &mut _41; _91 = BTreeMap::<(@Option<u64>, &[u8]), @Vec<&PublicKey>>::entry(move _92, copy _85) => bb58;
bb58: _90 = std::collections::btree_map::Entry::<'_, (@Option<u64>, &[u8]), @Vec<&PublicKey>>::or_default(move _91) => bb59;
bb59: _89 = @Vec::<&PublicKey>::push(copy _90, copy _67) => bb107;
bb60: _95 = &TimeoutCert.high_pqc; _93 = (move _94, move _95); _98 = discriminant((_93.0: @Option<u64>)); switchInt(move _98) -> [0: bb62, 1: bb63, otherwise: bb4];
bb61: _129 = CertError::HighQcPresence; _0 = std::result::Result::<(), CertError>::Err(move _129); goto -> bb96;
bb62: _145 = no_retag copy (_93.1: &@Option<message::Qc>); _96 = discriminant((*_145)); switchInt(move _96) -> [0: bb87, 1: bb61, otherwise: bb4];
bb63: _146 = no_retag copy (_93.1: &@Option<message::Qc>); _97 = discriminant((*_146)); switchInt(move _97) -> [1: bb64, 0: bb61, otherwise: bb4];
bb64: _99 = copy (((_93.0: @Option<u64>) as Some).0: u64); _147 = no_retag copy (_93.1: &@Option<message::Qc>); _100 = &(((*_147) as Some).0: message::Qc); _105 = &Qc.kind; _106 = const crypto::Verifier::<'_>::verify_tc_inner::promoted[0]; _104 = <VoteKind as PartialEq>::ne(move _105, move _106) => bb65;
bb65: switchInt(move _104) -> [0: bb66, otherwise: bb71];
bb66: _108 = &Qc.instance; _109 = &TimeoutCert.instance; _107 = <Hash32 as PartialEq>::ne(move _108, move _109) => bb67;
bb67: switchInt(move _107) -> [0: bb68, otherwise: bb71];
bb68: _111 = &Qc.epoch; _112 = &TimeoutCert.epoch; _110 = <EpochId as PartialEq>::ne(move _111, move _112) => bb69;
bb69: switchInt(move _110) -> [0: bb70, otherwise: bb71];
bb70: _114 = copy Qc.height; _115 = copy TimeoutCert.height; _113 = @highHeight(move _114, move _115); switchInt(move _113) -> [0: bb72, otherwise: bb71];
bb71: _103 = const true; goto -> bb75;
bb72: _117 = copy Qc.view; _116 = @highView(move _117, copy _99); switchInt(move _116) -> [0: bb74, otherwise: bb73];
bb73: _103 = Not(const false); goto -> bb75;
bb74: _103 = const false; goto -> bb75;
bb75: _118 = CertError::HighQcMismatch; _102 = reject_if::<CertError>(move _103, move _118) => bb76;
bb76: _101 = <std::result::Result<(), CertError> as Try>::branch(move _102) => bb77;
bb77: _119 = discriminant(_101); switchInt(move _119) -> [0: bb78, 1: bb79, otherwise: bb4];
bb78: switchInt(copy _3) -> [0: bb81, otherwise: bb80];
bb79: _120 = copy ((_101 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _120) => bb108;
bb80: _125 = Verifier::<'_>::verify_qc(copy _1, copy _100) => bb82;
bb81: _123 = const false; goto -> bb83;
bb82: _124 = &_125; _123 = std::result::Result::<(), CertError>::is_err(move _124) => bb109;
bb83: _126 = CertError::HighQcInvalid; _122 = reject_if::<CertError>(move _123, move _126) => bb84;
bb84: _121 = <std::result::Result<(), CertError> as Try>::branch(move _122) => bb85;
bb85: _127 = discriminant(_121); switchInt(move _127) -> [0: bb87, 1: bb86, otherwise: bb4];
bb86: _128 = copy ((_121 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _128) => bb110;
bb87: _149 = const false; _133 = move _41; _132 = <BTreeMap<(@Option<u64>, &[u8]), @Vec<&PublicKey>> as IntoIterator>::into_iter(move _133) => bb88;
bb88: _134 = {closure verify_tc_inner::{closure#2}} { tc: copy _2 }; _131 = <std::collections::btree_map::IntoIter<(@Option<u64>, &[u8]), @Vec<&PublicKey>> as Iterator>::map::<(@Vec<&PublicKey>, @Vec<u8>), {closure verify_tc_inner::{closure#2}}>(move _132, move _134) => bb89;
bb89: _130 = <std::iter::Map<std::collections::btree_map::IntoIter<(@Option<u64>, &[u8]), @Vec<&PublicKey>>, {closure verify_tc_inner::{closure#2}}> as Iterator>::collect::<@Vec<(@Vec<&PublicKey>, @Vec<u8>)>>(move _131) => bb90;
bb90: _148 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _138 = &_130; _137 = <@Vec<(@Vec<&PublicKey>, @Vec<u8>)> as Deref>::deref(copy _138) => bb91;
bb91: _139 = &TimeoutCert.agg_sig; _136 = <dyn Crypto as Crypto>::verify_aggregate_multi(copy _148, copy _137, copy _139) => bb92;
bb92: _135 = core::bool::<impl bool>::then_some::<()>(move _136, const ()) => bb93;
bb93: _140 = CertError::BadSignature; _0 = @Option::<()>::ok_or::<CertError>(move _135, move _140) => bb94;
bb94: drop(_130) => bb95;
bb95: _149 = const false; goto -> bb98;
bb96: drop(_41) => bb97;
bb97: _149 = const false; goto -> bb98;
bb98: return;
bb103: goto -> bb96;
bb104: goto -> bb96;
bb105: goto -> bb96;
bb106: goto -> bb96;
bb107: goto -> bb29;
bb108: goto -> bb96;
bb109: goto -> bb83;
bb110: goto -> bb96;""",
    'unordered': """bool
bb0: _4 = no_retag copy (_1.0: &message::TcEntry); _3 = copy TcEntry.signer; _0 = @unordered(move _3, copy _2); return;""",
    'hqAbove': """bool
bb0: _4 = no_retag copy (_1.0: &message::TimeoutCert); _3 = copy TimeoutCert.view; _0 = @hqAbove(copy _2, move _3); return;""",
    'group': """(@Vec<&PublicKey>, @Vec<u8>)
bb0: _19 = const false; _3 = copy ((_2.0: (@Option<u64>, &[u8])).0: @Option<u64>); _4 = copy ((_2.0: (@Option<u64>, &[u8])).1: &[u8]); _19 = const true; _5 = move (_2.1: @Vec<&types::PublicKey>); _7 = std::slice::<impl [u8]>::to_vec(copy _4) => bb1;
bb1: _6 = types::Bitmap::from_bytes(move _7) => bb2;
bb2: _19 = const false; _8 = move _5; _15 = no_retag copy ((*_1).0: &message::TimeoutCert); _10 = &TimeoutCert.instance; _16 = no_retag copy ((*_1).0: &message::TimeoutCert); _11 = &TimeoutCert.epoch; _17 = no_retag copy ((*_1).0: &message::TimeoutCert); _12 = copy TimeoutCert.height; _18 = no_retag copy ((*_1).0: &message::TimeoutCert); _13 = copy TimeoutCert.view; _14 = &_6; _9 = tmo_preimage(copy _10, copy _11, move _12, move _13, copy _3, copy _14) => bb3;
bb3: _0 = (move _8, move _9); drop(_6) => bb4;
bb4: _19 = const false; return;""",
    'maxHq': """@Option<u64>
bb0: _5 = &TimeoutCert.entries; _4 = <@Vec<TcEntry> as Deref>::deref(move _5) => bb1;
bb1: _3 = core::slice::<impl [TcEntry]>::iter(copy _4) => bb2;
bb2: _2 = <std::slice::Iter<'_, TcEntry> as Iterator>::filter_map::<u64, {closure max_hq::{closure#0}}>(move _3, const ZeroSized: {closure max_hq::{closure#0}}) => bb3;
bb3: _0 = <FilterMap<std::slice::Iter<'_, TcEntry>, {closure max_hq::{closure#0}}> as Iterator>::max(move _2) => bb4;
bb4: return;""",
    'maxHqEntry': """@Option<u64>
bb0: _0 = copy TcEntry.hq; return;""",
    'epochEq': """bool
bb0: _4 = copy ((*_1).0: u64); _5 = copy ((*_2).0: u64); _3 = Eq(move _4, move _5); switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1: _6 = &((*_1).1: types::Hash32); _7 = &((*_2).1: types::Hash32); _0 = <Hash32 as PartialEq>::eq(move _6, move _7) => bb3;
bb2: _0 = const false; goto -> bb3;
bb3: return;""",
    'quorum': """usize
bb0: _2 = fault_threshold(copy _1) => bb1;
bb1: _3 = SubWithOverflow(copy _1, copy _2); assert(!move (_3.1: bool), "attempt to compute `{} - {}`, which would overflow", copy _1, move _2) success bb2;
bb2: _0 = move (_3.0: usize); return;""",
    'faultThreshold': """usize
bb0: _2 = core::num::<impl usize>::saturating_sub(copy _1, const 1_usize) => bb1;
bb1: _3 = Eq(const 3_usize, const 0_usize); assert(!move _3, "attempt to divide `{}` by zero", copy _2) success bb2;
bb2: _0 = Div(move _2, const 3_usize); return;""",
    'rejectIf': """std::result::Result<(), E>
bb0: _6 = const false; _6 = const true; _4 = Not(copy _1); _3 = core::bool::<impl bool>::then_some::<()>(move _4, const ()) => bb1;
bb1: _6 = const false; _5 = move _2; _0 = @Option::<()>::ok_or::<E>(move _3, move _5) => bb2;
bb2: return;""",
}

LEAN_OPS = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def _ops(ops):
    return {name: (LEAN_OPS[op] if op in LEAN_OPS else op) for name, op in ops.items()}


def render_qc(ops):
    o = _ops(ops)
    return f"""-- Generated by scripts/formal/sumeragi_verifier_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledSignerKeysProgram
import Sumeragi.CompiledPoolProgram

/-! # Compiled QC verifier

The normal-return projection of the reviewed MIR of `Verifier::verify_qc`,
`Verifier::key`, `Verifier::verify_commit_qc` and its header closure
(`crates/iroha_sumeragi/src/crypto.rs`), with `reject_if`, `Qc::preimage`,
`Committee::q`, `quorum`, `fault_threshold` and the derived equalities of
`EpochId`, `Hash32` and `VoteKind`.

* `Committee::keys_of` is `CompiledSignerKeys.keysOf` (checked by
  `sumeragi_signer_keys_mir.py`); `vote_preimage` is
  `CompiledPoolProgram.voteBytes` (checked by `sumeragi_pool_mir.py`).
* Public keys are their identities (`Nat`), as in `CompiledSignerKeys`.
  `ValidatorIndex` is a natural number below `2^32`; `usize_of` is the identity
  on the supported targets (`usize` has at least 32 bits).
* The verdicts of `Crypto::verify_aggregate` and of `BlockHeader::hash` are
  observations: `agg` and `HeaderView.hash`.

Read from the MIR: the exact-quorum tests `pks.len() {o['qcFew']} q` (`TooFewSigners`)
and `pks.len() {o['qcMany']} q` (`TooManySigners`), the header height test
`{o['headerHeight']}`, and the kind `{o['commitKind']}` that `verify_commit_qc` requires. -/
namespace Sumeragi.CompiledVerifierProgram

open CertificateBitmap (Bytes)

/-- `CertError`. -/
inductive CertError where
  | wrongInstance | wrongEpoch | signerOutOfRange | malformedBitmap | tooFewSigners
  | tooManySigners | unorderedEntries | hqAboveView | highQcPresence | highQcMismatch
  | highQcInvalid | badSignature
  deriving DecidableEq, Repr

/-- `Verifier {{ crypto, instance, epoch, committee }}`: the authenticated instance, the
`EpochId {{ epoch, context }}` and the committee's keys. -/
structure Verifier where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  members : List Nat

/-- A `Qc`: the seven signed fields, the raw signer bitmap and the aggregate signature. -/
structure Qc where
  fields : VotePreimage.Fields
  signers : Bytes
  aggSig : Nat
  deriving DecidableEq

/-- `Crypto::verify_aggregate(pks, msg, agg)`. -/
abbrev Aggregate := List Nat → List UInt8 → Nat → Bool

/-- `Result::<(), CertError>::is_ok`. -/
def isOk : Except CertError Unit → Bool
  | .ok () => true
  | .error _ => false

/-- The derived `EpochId == EpochId`: epoch, then context. -/
def epochEq (e₁ : UInt64) (c₁ : VotePreimage.Hash32) (e₂ : UInt64) (c₂ : VotePreimage.Hash32) : Bool :=
  e₁ == e₂ && c₁ == c₂

/-- `Committee::q` = `quorum(n)` = `n - fault_threshold(n)`, with
`fault_threshold(n) = n.saturating_sub(1) / 3`; the checked subtraction cannot overflow. -/
def committeeQ (n : Nat) : Nat := n - (n - 1) / 3

/-- `Qc::preimage`: `vote_preimage(kind, instance, epoch, height, view, block_hash, result)`. -/
def qcPreimage (q : Qc) : List UInt8 :=
  CompiledPoolProgram.voteBytes ⟨q.fields.kind, q.fields.instanceId, q.fields.epoch, q.fields.epochContext,
    q.fields.height, q.fields.view, q.fields.blockHash, q.fields.result⟩

/-- `Verifier::verify_qc`. -/
def verifyQc (v : Verifier) (agg : Aggregate) (q : Qc) : Except CertError Unit :=
  if q.fields.instanceId ≠ v.instanceId then .error .wrongInstance
  else if !epochEq q.fields.epoch q.fields.epochContext v.epoch v.epochContext then .error .wrongEpoch
  else match CompiledSignerKeys.keysOf v.members q.signers with
    | none => .error .malformedBitmap
    | some pks =>
      if pks.length {o['qcFew']} committeeQ v.members.length then .error .tooFewSigners
      else if pks.length {o['qcMany']} committeeQ v.members.length then .error .tooManySigners
      else if agg pks (qcPreimage q) q.aggSig then .ok () else .error .badSignature

/-- `Verifier::key`. -/
def key (v : Verifier) (instanceId : VotePreimage.Hash32) (epoch : UInt64) (epochContext : VotePreimage.Hash32)
    (signer : Nat) : Except CertError Nat :=
  if instanceId ≠ v.instanceId then .error .wrongInstance
  else if !epochEq epoch epochContext v.epoch v.epochContext then .error .wrongEpoch
  else match v.members[signer]? with
    | none => .error .signerOutOfRange
    | some k => .ok k

/-- What the header closure of `verify_commit_qc` reads of a `BlockHeader`; `hash` is the
observed `header.hash(crypto)`. -/
structure HeaderView where
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  height : UInt64
  hash : VotePreimage.Hash32

/-- `Verifier::verify_commit_qc(qc, header)`. -/
def verifyCommitQc (v : Verifier) (agg : Aggregate) (q : Qc) (header : Option HeaderView) : Bool :=
  let headerOk := header.all fun h =>
    epochEq h.epoch h.epochContext v.epoch v.epochContext && decide (h.height {o['headerHeight']} q.fields.height) &&
      h.hash == q.fields.blockHash
  decide (q.fields.kind = {o['commitKind']}) && headerOk && isOk (verifyQc v agg q)

end Sumeragi.CompiledVerifierProgram
"""


def render_tc(ops):
    o = _ops(ops)
    return f"""-- Generated by scripts/formal/sumeragi_verifier_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledVerifierProgram

/-! # Compiled TC verifier

The normal-return projection of the reviewed MIR of `Verifier::verify_tc`,
`Verifier::verify_tc_with_verified_high_qc`, `Verifier::verify_tc_inner` and its
three closures (`crates/iroha_sumeragi/src/crypto.rs`), and
`TimeoutCert::max_hq` with its closure (`message.rs`).

* `BTreeMap<(Option<u64>, &[u8]), Vec<&PublicKey>>` is an association list in
  ascending key order (`keyLt`: the derived tuple order, `None` first, then the
  load bytes lexicographically), `entry(k).or_default().push(pk)` is `groupPush`,
  and `into_iter` visits it in that order. `Bitmap::as_bytes` returns the load's
  bytes and `Bitmap::from_bytes(bytes.to_vec())` a bitmap of exactly those bytes.
  `Iterator::max` over `u64` returns the greatest element. These collection
  semantics are trusted.
* `Bitmap::is_well_formed(load, Committee::n(c))` is
  `CompiledSignerKeys.widthOK` over the member count (the reviewed `well_formed`
  and `n` programs of `sumeragi_signer_keys_mir.py`).
* The verdict of `Crypto::verify_aggregate_multi` is the observation `multi`;
  the bytes of `tmo_preimage(instance, epoch, height, view, hq, load)` are `tmo`
  of its arguments (the encoder is `TmoEncoderProgram.tmoBytes`).

Read from the MIR: the exact-quorum tests `entries.len() {o['tcFew']} q` and
`entries.len() {o['tcMany']} q`, the order test `entry.signer {o['unordered']} previous`
(`UnorderedEntries`), the range test `hq {o['hqAbove']} tc.view` (`HqAboveView`), the
load test (`MalformedBitmap`, §2.1), the attached QC's kind `{o['prepareKind']}`, height
test `{o['highHeight']}` and view test `{o['highView']}`. -/
namespace Sumeragi.CompiledTcVerifierProgram

open CompiledVerifierProgram

/-- `TcEntry {{ signer, hq, load }}`; `load` is the bytes of the signed load attestation. -/
structure TcEntry where
  signer : Nat
  hq : Option UInt64
  load : List UInt8
  deriving DecidableEq, Repr

/-- `TimeoutCert {{ instance, epoch, height, view, entries, agg_sig, high_pqc }}`. -/
structure TimeoutCert where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  height : UInt64
  view : UInt64
  entries : List TcEntry
  aggSig : Nat
  highPqc : Option Qc
  deriving DecidableEq

/-- The arguments of `tmo_preimage`. -/
structure TmoArgs where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  height : UInt64
  view : UInt64
  hq : Option UInt64
  load : List UInt8
  deriving DecidableEq

/-- `Crypto::verify_aggregate_multi(groups, agg)`. -/
abbrev MultiAggregate := List (List Nat × List UInt8) → Nat → Bool

/-- `TimeoutCert::max_hq`: `entries.iter().filter_map(|e| e.hq).max()`. -/
def maxHq (entries : List TcEntry) : Option UInt64 :=
  (entries.filterMap TcEntry.hq).foldl
    (fun acc x => some (match acc with | none => x | some a => if a ≤ x then x else a)) none

/-- The derived order of `Option<u64>`: `None` first. -/
def hqLt : Option UInt64 → Option UInt64 → Bool
  | none, some _ => true
  | some a, some b => decide (a < b)
  | _, _ => false

/-- The derived order of `&[u8]`: lexicographic, a proper prefix first. -/
def bytesLt : List UInt8 → List UInt8 → Bool
  | [], _ :: _ => true
  | a :: x, b :: y => decide (a < b) || (a == b && bytesLt x y)
  | _, _ => false

/-- A group key: the signed `(hq, load)`. -/
abbrev Key := Option UInt64 × List UInt8

/-- The derived order of `(Option<u64>, &[u8])`. -/
def keyLt (a b : Key) : Bool := hqLt a.1 b.1 || (a.1 == b.1 && bytesLt a.2 b.2)

/-- The signer groups, by signed `(hq, load)`. -/
abbrev Groups := List (Key × List Nat)

/-- `groups.entry((hq, load)).or_default().push(pk)`. -/
def groupPush : Groups → Key → Nat → Groups
  | [], k, pk => [(k, [pk])]
  | (k', pks) :: rest, k, pk =>
    if k' = k then (k', pks ++ [pk]) :: rest
    else if keyLt k k' then (k, [pk]) :: (k', pks) :: rest
    else (k', pks) :: groupPush rest k pk

/-- The entry loop of `verify_tc_inner`. -/
def scan (members : List Nat) (view : UInt64) : Option Nat → Groups → List TcEntry → Except CertError Groups
  | _, g, [] => .ok g
  | previous, g, e :: rest =>
    if previous.any (fun p => decide (e.signer {o['unordered']} p)) then .error .unorderedEntries
    else match members[e.signer]? with
      | none => .error .signerOutOfRange
      | some pk =>
        if e.hq.any (fun hq => decide (hq {o['hqAbove']} view)) then .error .hqAboveView
        else if !CompiledSignerKeys.widthOK members.length e.load then .error .malformedBitmap
        else scan members view (some e.signer) (groupPush g (e.hq, e.load) pk) rest

/-- The `match (tc.max_hq(), &tc.high_pqc)` of `verify_tc_inner`. -/
def highCheck (v : Verifier) (agg : Aggregate) (tc : TimeoutCert) (checkHighQc : Bool) : Except CertError Unit :=
  match maxHq tc.entries, tc.highPqc with
  | none, none => .ok ()
  | some m, some qc =>
    if qc.fields.kind ≠ {o['prepareKind']} ∨ qc.fields.instanceId ≠ tc.instanceId ∨
        epochEq qc.fields.epoch qc.fields.epochContext tc.epoch tc.epochContext = false ∨
        qc.fields.height {o['highHeight']} tc.height ∨ qc.fields.view {o['highView']} m then .error .highQcMismatch
    else if checkHighQc && !isOk (verifyQc v agg qc) then .error .highQcInvalid
    else .ok ()
  | _, _ => .error .highQcPresence

/-- The groups passed to `verify_aggregate_multi`. -/
def tmoGroups (tmo : TmoArgs → List UInt8) (tc : TimeoutCert) (g : Groups) : List (List Nat × List UInt8) :=
  g.map fun e => (e.2, tmo ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.1.1, e.1.2⟩)

/-- `Verifier::verify_tc_inner(tc, check_high_qc)`. -/
def verifyTcInner (v : Verifier) (agg : Aggregate) (multi : MultiAggregate) (tmo : TmoArgs → List UInt8)
    (tc : TimeoutCert) (checkHighQc : Bool) : Except CertError Unit :=
  if tc.instanceId ≠ v.instanceId then .error .wrongInstance
  else if !epochEq tc.epoch tc.epochContext v.epoch v.epochContext then .error .wrongEpoch
  else if tc.entries.length {o['tcFew']} committeeQ v.members.length then .error .tooFewSigners
  else if tc.entries.length {o['tcMany']} committeeQ v.members.length then .error .tooManySigners
  else match scan v.members tc.view none [] tc.entries with
    | .error e => .error e
    | .ok groups =>
      match highCheck v agg tc checkHighQc with
      | .error e => .error e
      | .ok () => if multi (tmoGroups tmo tc groups) tc.aggSig then .ok () else .error .badSignature

/-- `Verifier::verify_tc`. -/
def verifyTc (v : Verifier) (agg : Aggregate) (multi : MultiAggregate) (tmo : TmoArgs → List UInt8)
    (tc : TimeoutCert) : Except CertError Unit :=
  verifyTcInner v agg multi tmo tc true

/-- `Verifier::verify_tc_with_verified_high_qc`. -/
def verifyTcWithVerifiedHighQc (v : Verifier) (agg : Aggregate) (multi : MultiAggregate)
    (tmo : TmoArgs → List UInt8) (tc : TimeoutCert) : Except CertError Unit :=
  verifyTcInner v agg multi tmo tc false

end Sumeragi.CompiledTcVerifierProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, EXPECTED, "verifier")
    return render_qc(ops)


def generate_tc(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, EXPECTED, "verifier")
    return render_tc(ops)


# The TC program, for the reducer gate's module list (`OUTPUT`, `generate`).
tc = SimpleNamespace(OUTPUT=TC_OUTPUT, generate=generate_tc)


def _both(mir):
    return {OUTPUT: generate(mir), TC_OUTPUT: generate_tc(mir)}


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
        for output, expected in _both(source).items():
            previous = output.read_text(encoding="utf-8") if output.exists() else None
            if args.write:
                if expected != previous:
                    output.write_text(expected, encoding="utf-8")
            elif expected != previous:
                raise Unsupported(f"generated {output.name} differs")
    except Unsupported as error:
        print(error)
        return 1
    print("compiled QC and TC verifiers match reducer MIR")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
