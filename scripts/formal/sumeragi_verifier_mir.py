#!/usr/bin/env python3
"""Compile the reducer's certificate verifier (`crypto.rs` `Verifier`) from the pinned rustc MIR.

`Verifier::verify_qc` and `Verifier::verify_tc_inner` decide which certificates the
Core accepts on a cache miss. This translator reads the complete normal basic
blocks of

* `Verifier::verify_qc`, `Verifier::key`, `Verifier::verify_commit_qc` and its
  header closure, the promoted `VoteKind::Commit` it compares against;
* `Verifier::verify_tc`, `Verifier::verify_tc_with_verified_high_qc`,
  `Verifier::verify_tc_inner`, its four closures (the fourth builds the load
  attestation groups, §2.1) and its promoted `VoteKind::Prepare`, and
  `TimeoutCert::max_hq` with its closure;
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
generated program takes them as parameters. The bytes of `load_preimage` are the
opaque `loadBytes` (the encoder is not compiled; `golden_signing_preimages` pins
it). The load range test `loaded_since > Some(view)` is the derived `PartialOrd`
of `Option<u64>` (`None` first), pinned in the template with its MLA3 constant.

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
    "loadGroup": (CRYPTO, "verify_tc_inner::{closure#3}", None),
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
    "highHeight": ("verifyTcInner", r"_119 = (Ne|Eq)\(move _120, move _121\)", ("Ne", "Eq")),
    "highView": ("verifyTcInner", r"_122 = (Ne|Eq)\(move _123, copy _105\)", ("Ne", "Eq")),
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
bb0: _161 = const false; _160 = const false; _8 = &TimeoutCert.instance; _7 = &_8; _9 = &((*_1).1: &types::Hash32); _6 = <&Hash32 as PartialEq>::ne(move _7, move _9) => bb1;
bb1: _10 = CertError::WrongInstance; _5 = reject_if::<CertError>(move _6, move _10) => bb2;
bb2: _4 = <std::result::Result<(), CertError> as Try>::branch(move _5) => bb3;
bb3: _11 = discriminant(_4); switchInt(move _11) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _17 = &TimeoutCert.epoch; _16 = &_17; _18 = &((*_1).2: &types::EpochId); _15 = <&EpochId as PartialEq>::ne(move _16, move _18) => bb7;
bb6: _12 = copy ((_4 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _12) => bb105;
bb7: _19 = CertError::WrongEpoch; _14 = reject_if::<CertError>(move _15, move _19) => bb8;
bb8: _13 = <std::result::Result<(), CertError> as Try>::branch(move _14) => bb9;
bb9: _20 = discriminant(_13); switchInt(move _20) -> [0: bb10, 1: bb11, otherwise: bb4];
bb10: _26 = &TimeoutCert.entries; _25 = @Vec::<TcEntry>::len(move _26) => bb12;
bb11: _21 = copy ((_13 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _21) => bb105;
bb12: _153 = no_retag copy ((*_1).3: &types::Committee); _27 = Committee::q(copy _153) => bb13;
bb13: _24 = @tcFew(move _25, move _27); _28 = CertError::TooFewSigners; _23 = reject_if::<CertError>(move _24, move _28) => bb14;
bb14: _22 = <std::result::Result<(), CertError> as Try>::branch(move _23) => bb15;
bb15: _29 = discriminant(_22); switchInt(move _29) -> [0: bb16, 1: bb17, otherwise: bb4];
bb16: _36 = &TimeoutCert.entries; _35 = @Vec::<TcEntry>::len(move _36) => bb18;
bb17: _30 = copy ((_22 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _30) => bb105;
bb18: _154 = no_retag copy ((*_1).3: &types::Committee); _37 = Committee::q(copy _154) => bb19;
bb19: _34 = @tcMany(move _35, move _37); switchInt(move _34) -> [0: bb21, otherwise: bb20];
bb20: _33 = Not(const false); goto -> bb22;
bb21: _33 = const false; goto -> bb22;
bb22: _38 = CertError::TooManySigners; _32 = reject_if::<CertError>(move _33, move _38) => bb23;
bb23: _31 = <std::result::Result<(), CertError> as Try>::branch(move _32) => bb24;
bb24: _39 = discriminant(_31); switchInt(move _39) -> [0: bb25, 1: bb26, otherwise: bb4];
bb25: _161 = const true; _41 = BTreeMap::<@Option<u64>, @Vec<&PublicKey>>::new() => bb27;
bb26: _40 = copy ((_31 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _40) => bb105;
bb27: _42 = BTreeMap::<u64, @Vec<&PublicKey>>::new() => bb28;
bb28: _160 = const true; _43 = @Option::<u32>::None; _45 = &TimeoutCert.entries; _44 = <&@Vec<TcEntry> as IntoIterator>::into_iter(move _45) => bb29;
bb29: _46 = move _44; goto -> bb30;
bb30: _48 = &mut _46; _47 = <std::slice::Iter<'_, TcEntry> as Iterator>::next(copy _48) => bb31;
bb31: _49 = discriminant(_47); switchInt(move _49) -> [0: bb33, 1: bb32, otherwise: bb4];
bb32: _50 = copy ((_47 as Some).0: &message::TcEntry); _54 = copy _43; _55 = {closure verify_tc_inner::{closure#0}} { entry: copy _50 }; _53 = @Option::<u32>::is_some_and::<{closure verify_tc_inner::{closure#0}}>(move _54, move _55) => bb34;
bb33: _100 = TimeoutCert::max_hq(copy _2) => bb63;
bb34: _56 = CertError::UnorderedEntries; _52 = reject_if::<CertError>(move _53, move _56) => bb35;
bb35: _51 = <std::result::Result<(), CertError> as Try>::branch(move _52) => bb36;
bb36: _57 = discriminant(_51); switchInt(move _57) -> [0: bb37, 1: bb38, otherwise: bb4];
bb37: _60 = copy TcEntry.signer; _59 = @Option::<u32>::Some(move _60); _43 = move _59; _155 = no_retag copy ((*_1).3: &types::Committee); _64 = copy TcEntry.signer; _63 = Committee::get(copy _155, move _64) => bb39;
bb38: _58 = copy ((_51 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _58) => bb112;
bb39: _65 = CertError::SignerOutOfRange; _62 = @Option::<&PublicKey>::ok_or::<CertError>(move _63, move _65) => bb40;
bb40: _61 = <std::result::Result<&PublicKey, CertError> as Try>::branch(move _62) => bb41;
bb41: _66 = discriminant(_61); switchInt(move _66) -> [0: bb42, 1: bb43, otherwise: bb4];
bb42: _68 = copy ((_61 as Continue).0: &types::PublicKey); _72 = copy TcEntry.hq; _73 = {closure verify_tc_inner::{closure#1}} { tc: copy _2 }; _71 = @Option::<u64>::is_some_and::<{closure verify_tc_inner::{closure#1}}>(move _72, move _73) => bb44;
bb43: _67 = copy ((_61 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _67) => bb113;
bb44: _74 = CertError::HqAboveView; _70 = reject_if::<CertError>(move _71, move _74) => bb45;
bb45: _69 = <std::result::Result<(), CertError> as Try>::branch(move _70) => bb46;
bb46: _75 = discriminant(_69); switchInt(move _75) -> [0: bb47, 1: bb48, otherwise: bb4];
bb47: _81 = &TcEntry.loaded_since; _84 = copy TimeoutCert.view; _83 = @Option::<u64>::Some(move _84); _82 = &_83; _80 = <@Option<u64> as PartialOrd>::gt(move _81, move _82) => bb49;
bb48: _76 = copy ((_69 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _76) => bb114;
bb49: switchInt(move _80) -> [0: bb51, otherwise: bb50];
bb50: _79 = Not(const false); goto -> bb52;
bb51: _79 = const false; goto -> bb52;
bb52: _85 = CertError::HqAboveView; _78 = reject_if::<CertError>(move _79, move _85) => bb53;
bb53: _77 = <std::result::Result<(), CertError> as Try>::branch(move _78) => bb54;
bb54: _86 = discriminant(_77); switchInt(move _86) -> [0: bb55, 1: bb56, otherwise: bb4];
bb55: _91 = &mut _41; _92 = copy TcEntry.hq; _90 = BTreeMap::<@Option<u64>, @Vec<&PublicKey>>::entry(move _91, move _92) => bb57;
bb56: _87 = copy ((_77 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _87) => bb115;
bb57: _89 = std::collections::btree_map::Entry::<'_, @Option<u64>, @Vec<&PublicKey>>::or_default(move _90) => bb58;
bb58: _88 = @Vec::<&PublicKey>::push(copy _89, copy _68) => bb59;
bb59: _93 = discriminant(TcEntry.loaded_since); switchInt(move _93) -> [1: bb60, 0: bb30, otherwise: bb4];
bb60: _94 = copy ((TcEntry.loaded_since as Some).0: u64); _98 = &mut _42; _97 = BTreeMap::<u64, @Vec<&PublicKey>>::entry(move _98, copy _94) => bb61;
bb61: _96 = std::collections::btree_map::Entry::<'_, u64, @Vec<&PublicKey>>::or_default(move _97) => bb62;
bb62: _95 = @Vec::<&PublicKey>::push(copy _96, copy _68) => bb116;
bb63: _101 = &TimeoutCert.high_pqc; _99 = (move _100, move _101); _104 = discriminant((_99.0: @Option<u64>)); switchInt(move _104) -> [0: bb65, 1: bb66, otherwise: bb4];
bb64: _135 = CertError::HighQcPresence; _0 = std::result::Result::<(), CertError>::Err(move _135); goto -> bb102;
bb65: _156 = no_retag copy (_99.1: &@Option<message::Qc>); _102 = discriminant((*_156)); switchInt(move _102) -> [0: bb90, 1: bb64, otherwise: bb4];
bb66: _157 = no_retag copy (_99.1: &@Option<message::Qc>); _103 = discriminant((*_157)); switchInt(move _103) -> [1: bb67, 0: bb64, otherwise: bb4];
bb67: _105 = copy (((_99.0: @Option<u64>) as Some).0: u64); _158 = no_retag copy (_99.1: &@Option<message::Qc>); _106 = &(((*_158) as Some).0: message::Qc); _111 = &Qc.kind; _112 = const crypto::Verifier::<'_>::verify_tc_inner::promoted[0]; _110 = <VoteKind as PartialEq>::ne(move _111, move _112) => bb68;
bb68: switchInt(move _110) -> [0: bb69, otherwise: bb74];
bb69: _114 = &Qc.instance; _115 = &TimeoutCert.instance; _113 = <Hash32 as PartialEq>::ne(move _114, move _115) => bb70;
bb70: switchInt(move _113) -> [0: bb71, otherwise: bb74];
bb71: _117 = &Qc.epoch; _118 = &TimeoutCert.epoch; _116 = <EpochId as PartialEq>::ne(move _117, move _118) => bb72;
bb72: switchInt(move _116) -> [0: bb73, otherwise: bb74];
bb73: _120 = copy Qc.height; _121 = copy TimeoutCert.height; _119 = @highHeight(move _120, move _121); switchInt(move _119) -> [0: bb75, otherwise: bb74];
bb74: _109 = const true; goto -> bb78;
bb75: _123 = copy Qc.view; _122 = @highView(move _123, copy _105); switchInt(move _122) -> [0: bb77, otherwise: bb76];
bb76: _109 = Not(const false); goto -> bb78;
bb77: _109 = const false; goto -> bb78;
bb78: _124 = CertError::HighQcMismatch; _108 = reject_if::<CertError>(move _109, move _124) => bb79;
bb79: _107 = <std::result::Result<(), CertError> as Try>::branch(move _108) => bb80;
bb80: _125 = discriminant(_107); switchInt(move _125) -> [0: bb81, 1: bb82, otherwise: bb4];
bb81: switchInt(copy _3) -> [0: bb84, otherwise: bb83];
bb82: _126 = copy ((_107 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _126) => bb117;
bb83: _131 = Verifier::<'_>::verify_qc(copy _1, copy _106) => bb85;
bb84: _129 = const false; goto -> bb86;
bb85: _130 = &_131; _129 = std::result::Result::<(), CertError>::is_err(move _130) => bb118;
bb86: _132 = CertError::HighQcInvalid; _128 = reject_if::<CertError>(move _129, move _132) => bb87;
bb87: _127 = <std::result::Result<(), CertError> as Try>::branch(move _128) => bb88;
bb88: _133 = discriminant(_127); switchInt(move _133) -> [0: bb90, 1: bb89, otherwise: bb4];
bb89: _134 = copy ((_127 as Break).0: std::result::Result<std::convert::Infallible, crypto::CertError>); _0 = <std::result::Result<(), CertError> as FromResidual<std::result::Result<Infallible, CertError>>>::from_residual(copy _134) => bb119;
bb90: _161 = const false; _139 = move _41; _138 = <BTreeMap<@Option<u64>, @Vec<&PublicKey>> as IntoIterator>::into_iter(move _139) => bb91;
bb91: _140 = {closure verify_tc_inner::{closure#2}} { tc: copy _2 }; _137 = <std::collections::btree_map::IntoIter<@Option<u64>, @Vec<&PublicKey>> as Iterator>::map::<(@Vec<&PublicKey>, @Vec<u8>), {closure verify_tc_inner::{closure#2}}>(move _138, move _140) => bb92;
bb92: _136 = <std::iter::Map<std::collections::btree_map::IntoIter<@Option<u64>, @Vec<&PublicKey>>, {closure verify_tc_inner::{closure#2}}> as Iterator>::collect::<@Vec<(@Vec<&PublicKey>, @Vec<u8>)>>(move _137) => bb93;
bb93: _142 = &mut _136; _160 = const false; _145 = move _42; _144 = <BTreeMap<u64, @Vec<&PublicKey>> as IntoIterator>::into_iter(move _145) => bb94;
bb94: _146 = {closure verify_tc_inner::{closure#3}} { tc: copy _2 }; _143 = <std::collections::btree_map::IntoIter<u64, @Vec<&PublicKey>> as Iterator>::map::<(@Vec<&PublicKey>, @Vec<u8>), {closure verify_tc_inner::{closure#3}}>(move _144, move _146) => bb95;
bb95: _141 = <@Vec<(@Vec<&PublicKey>, @Vec<u8>)> as Extend<(@Vec<&PublicKey>, @Vec<u8>)>>::extend::<std::iter::Map<std::collections::btree_map::IntoIter<u64, @Vec<&PublicKey>>, {closure verify_tc_inner::{closure#3}}>>(move _142, move _143) => bb96;
bb96: _159 = no_retag copy ((*_1).0: &dyn crypto::Crypto); _150 = &_136; _149 = <@Vec<(@Vec<&PublicKey>, @Vec<u8>)> as Deref>::deref(copy _150) => bb97;
bb97: _151 = &TimeoutCert.agg_sig; _148 = <dyn Crypto as Crypto>::verify_aggregate_multi(copy _159, copy _149, copy _151) => bb98;
bb98: _147 = core::bool::<impl bool>::then_some::<()>(move _148, const ()) => bb99;
bb99: _152 = CertError::BadSignature; _0 = @Option::<()>::ok_or::<CertError>(move _147, move _152) => bb100;
bb100: drop(_136) => bb101;
bb101: _160 = const false; _161 = const false; goto -> bb105;
bb102: drop(_42) => bb103;
bb103: _160 = const false; drop(_41) => bb104;
bb104: _161 = const false; goto -> bb105;
bb105: return;
bb112: goto -> bb102;
bb113: goto -> bb102;
bb114: goto -> bb102;
bb115: goto -> bb102;
bb116: goto -> bb30;
bb117: goto -> bb102;
bb118: goto -> bb86;
bb119: goto -> bb102;""",
    'unordered': """bool
bb0: _4 = no_retag copy (_1.0: &message::TcEntry); _3 = copy TcEntry.signer; _0 = @unordered(move _3, copy _2); return;""",
    'hqAbove': """bool
bb0: _4 = no_retag copy (_1.0: &message::TimeoutCert); _3 = copy TimeoutCert.view; _0 = @hqAbove(copy _2, move _3); return;""",
    'group': """(@Vec<&PublicKey>, @Vec<u8>)
bb0: _3 = copy (_2.0: @Option<u64>); _4 = move (_2.1: @Vec<&types::PublicKey>); _5 = move _4; _11 = no_retag copy ((*_1).0: &message::TimeoutCert); _7 = &TimeoutCert.instance; _12 = no_retag copy ((*_1).0: &message::TimeoutCert); _8 = &TimeoutCert.epoch; _13 = no_retag copy ((*_1).0: &message::TimeoutCert); _9 = copy TimeoutCert.height; _14 = no_retag copy ((*_1).0: &message::TimeoutCert); _10 = copy TimeoutCert.view; _6 = tmo_preimage(copy _7, copy _8, move _9, move _10, copy _3) => bb1;
bb1: _0 = (move _5, move _6); return;""",
    'loadGroup': """(@Vec<&PublicKey>, @Vec<u8>)
bb0: _3 = copy (_2.0: u64); _4 = move (_2.1: @Vec<&types::PublicKey>); _5 = move _4; _11 = no_retag copy ((*_1).0: &message::TimeoutCert); _7 = &TimeoutCert.instance; _12 = no_retag copy ((*_1).0: &message::TimeoutCert); _8 = &TimeoutCert.epoch; _13 = no_retag copy ((*_1).0: &message::TimeoutCert); _9 = copy TimeoutCert.height; _14 = no_retag copy ((*_1).0: &message::TimeoutCert); _10 = copy TimeoutCert.view; _6 = load_preimage(copy _7, copy _8, move _9, move _10, copy _3) => bb1;
bb1: _0 = (move _5, move _6); return;""",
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
four closures (`crates/iroha_sumeragi/src/crypto.rs`), and
`TimeoutCert::max_hq` with its closure (`message.rs`).

* `BTreeMap<Option<u64>, Vec<&PublicKey>>` and `BTreeMap<u64, Vec<&PublicKey>>`
  are association lists in ascending key order (`None` first),
  `entry(k).or_default().push(pk)` is `groupPush` and `loadPush`, `into_iter`
  visits them in that order, and `Vec::extend` appends. `Iterator::max` over
  `u64` returns the greatest element, and `Option<u64>`'s derived `>` is
  `None` below every `Some`. These semantics are trusted.
* The verdict of `Crypto::verify_aggregate_multi` is the observation `multi`;
  the bytes of `tmo_preimage(instance, epoch, height, view, hq)` are `tmo` of its
  arguments, and those of `load_preimage(instance, epoch, height, view, since)`
  are the opaque `loadBytes` (neither encoder is compiled here).

Read from the MIR: the exact-quorum tests `entries.len() {o['tcFew']} q` and
`entries.len() {o['tcMany']} q`, the order test `entry.signer {o['unordered']} previous`
(`UnorderedEntries`), the range test `hq {o['hqAbove']} tc.view` (`HqAboveView`), the
load range test `loaded_since > Some(tc.view)` (`HqAboveView`, §2.1, pinned), the
attached QC's kind `{o['prepareKind']}`, height test `{o['highHeight']}` and view test `{o['highView']}`. -/
namespace Sumeragi.CompiledTcVerifierProgram

open CompiledVerifierProgram

/-- `TcEntry {{ signer, hq, loaded_since }}`. -/
structure TcEntry where
  signer : Nat
  hq : Option UInt64
  loadedSince : Option UInt64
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
  deriving DecidableEq

/-- The arguments of `load_preimage`. -/
structure LoadArgs where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  height : UInt64
  view : UInt64
  since : UInt64
  deriving DecidableEq

/-- The bytes of `load_preimage` (§3.3, kind `0x07`): not compiled here. -/
opaque loadBytes : LoadArgs → List UInt8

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

/-- The signer groups, by `hq`. -/
abbrev Groups := List (Option UInt64 × List Nat)

/-- `groups.entry(hq).or_default().push(pk)`. -/
def groupPush : Groups → Option UInt64 → Nat → Groups
  | [], k, pk => [(k, [pk])]
  | (k', pks) :: rest, k, pk =>
    if k' = k then (k', pks ++ [pk]) :: rest
    else if hqLt k k' then (k, [pk]) :: (k', pks) :: rest
    else (k', pks) :: groupPush rest k pk

/-- The attesting signer groups, by `loaded_since`. -/
abbrev LoadGroups := List (UInt64 × List Nat)

/-- `if let Some(since) = loaded_since {{ loads.entry(since).or_default().push(pk) }}`. -/
def loadPush : LoadGroups → Option UInt64 → Nat → LoadGroups
  | l, none, _ => l
  | [], some k, pk => [(k, [pk])]
  | (k', pks) :: rest, some k, pk =>
    if k' = k then (k', pks ++ [pk]) :: rest
    else if k < k' then (k, [pk]) :: (k', pks) :: rest
    else (k', pks) :: loadPush rest (some k) pk

/-- The entry loop of `verify_tc_inner`. -/
def scan (members : List Nat) (view : UInt64) :
    Option Nat → Groups → LoadGroups → List TcEntry → Except CertError (Groups × LoadGroups)
  | _, g, l, [] => .ok (g, l)
  | previous, g, l, e :: rest =>
    if previous.any (fun p => decide (e.signer {o['unordered']} p)) then .error .unorderedEntries
    else match members[e.signer]? with
      | none => .error .signerOutOfRange
      | some pk =>
        if e.hq.any (fun hq => decide (hq {o['hqAbove']} view)) then .error .hqAboveView
        else if e.loadedSince.any (fun s => decide (s > view)) then .error .hqAboveView
        else scan members view (some e.signer) (groupPush g e.hq pk) (loadPush l e.loadedSince pk) rest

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

/-- The timeout groups passed to `verify_aggregate_multi`. -/
def tmoGroups (tmo : TmoArgs → List UInt8) (tc : TimeoutCert) (g : Groups) : List (List Nat × List UInt8) :=
  g.map fun e => (e.2, tmo ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.1⟩)

/-- The load attestation groups appended to them. -/
def loadGroups (tc : TimeoutCert) (l : LoadGroups) : List (List Nat × List UInt8) :=
  l.map fun e => (e.2, loadBytes ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.1⟩)

/-- `Verifier::verify_tc_inner(tc, check_high_qc)`. -/
def verifyTcInner (v : Verifier) (agg : Aggregate) (multi : MultiAggregate) (tmo : TmoArgs → List UInt8)
    (tc : TimeoutCert) (checkHighQc : Bool) : Except CertError Unit :=
  if tc.instanceId ≠ v.instanceId then .error .wrongInstance
  else if !epochEq tc.epoch tc.epochContext v.epoch v.epochContext then .error .wrongEpoch
  else if tc.entries.length {o['tcFew']} committeeQ v.members.length then .error .tooFewSigners
  else if tc.entries.length {o['tcMany']} committeeQ v.members.length then .error .tooManySigners
  else match scan v.members tc.view none [] [] tc.entries with
    | .error e => .error e
    | .ok (groups, loads) =>
      match highCheck v agg tc checkHighQc with
      | .error e => .error e
      | .ok () =>
        if multi (tmoGroups tmo tc groups ++ loadGroups tc loads) tc.aggSig then .ok ()
        else .error .badSignature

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
