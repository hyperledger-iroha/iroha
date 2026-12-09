#!/usr/bin/env python3
"""Translate the signing sites of the pinned reducer. All results concern normal calls."""
from __future__ import annotations

import argparse
from dataclasses import dataclass, replace
from functools import lru_cache
from pathlib import Path
import re

import sumeragi_reducer_mir as reader
from sumeragi_reducer_mir import Unsupported
from isi_catalog import ROOT

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledSigningProgram.lean"


@lru_cache(maxsize=1)
def aggregate_rows(mir):
    """Index the named aggregate statements once across the pinned multi-MB library."""
    return "\n".join(re.findall(r"^        _\d+ = [\w:]+ \{ .* \};$", mir, re.M))


def fields(mir, typ):
    return reader.fields(aggregate_rows(mir), typ)


SCHEMA_ITEMS = {
    "record": ("votes", "record_vote", "(_1: &mut Core, _2: Me, _3: VoteKind, _4: (Hash32, Hash32)) -> std::option::Option<Vote>"),
    "cast": ("votes", "cast_vote", "(_1: &mut Core, _2: Me, _3: VoteKind, _4: (Hash32, Hash32)) -> ()"),
    "persist": ("machine", "persist", "(_1: &mut Core) -> ()"),
    "cache_filter": ("votes", "record_vote::{closure#0}", "(_1: @cache_filter, _2: &&SafetyRecord) -> bool"),
    "cache_match": ("votes", "record_vote::{closure#0}::{closure#0}", "(_1: @cache_match, _2: RecordedVote) -> bool"),
    "cache_get": ("votes", "record_vote::{closure#1}", "(_1: @cache_get, _2: &SafetyRecord) -> std::option::Option<Signature>"),
    "cfg_dead": ("votes", "record_vote::{closure#2}", "(_1: @cfg_dead, _2: &SafetyRecord) -> std::option::Option<RecordedVote>"),
    "phase_eq": ("message", "eq", "(_1: &VoteKind, _2: &VoteKind) -> bool"),
    "is_commit": ("votes", "record_vote::promoted[0]", ": &VoteKind ="),
    "is_prepare": ("votes", "record_vote::promoted[1]", ": &VoteKind ="),
}


def record_items(mir):
    paths = {k: "crates/iroha_sumeragi/src/" + v for k, v in
             [("message", "message.rs"), ("votes", "machine/votes.rs"), ("machine", "machine/mod.rs")]}
    items, aliases = {}, {}
    for name, (owner, method, abi) in SCHEMA_ITEMS.items():
        prefix = "const" if abi.startswith(":") else "fn"
        path = re.escape(paths[owner])
        pattern = (rf"^{prefix} {owner}::<impl at {path}:\d+:\d+: \d+:\d+>::" + re.escape(method)
                   + re.escape(abi).replace("@" + name, rf"(\{{closure@{path}:\d+:\d+: \d+:\d+\}})") + r" \{$")
        hits = list(re.finditer(pattern, mir, re.M))
        if len(hits) != 1:
            raise Unsupported(f"{name}: expected one typed {method}")
        h = hits[0]
        if h.lastindex:
            if h[1] in aliases:
                raise Unsupported(f"{name}: duplicate closure")
            aliases[h[1]] = "@" + name
        end = mir.find("\n}", h.end())
        if end < 0:
            raise Unsupported(f"{name}: incomplete body")
        items[name] = mir[h.end():end]
    return items, aliases


def record_graph(body, aliases):
    """Keep cleanup and impossible edges. Normalize only exact type and closure identities."""
    for token, alias in aliases.items():
        body = body.replace(token, alias)
    body = body.replace("std::option::Option", "Option").replace("std::vec::Vec", "Vec")
    graph = {}
    first = re.search(r"^    bb\d+", body, re.M)
    if first is None:
        raise Unsupported("missing entry")
    for line in body[:first.start()].splitlines():
        if not re.fullmatch(r"\s*(?:let (?:mut )?_\d+: .+;|debug .+ => .+;|scope \d+ \{|\})?", line):
            raise Unsupported(f"unrecognized MIR declaration: {line}")
    for chunk in body[first.start():].strip("\n").split("\n\n"):
        lines = chunk.splitlines()
        head = re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", lines[0])
        if not head or lines[-1] != "    }" or int(head[1]) in graph:
            raise Unsupported(f"malformed or duplicate block: {lines[0]}")
        ins = []
        for line in lines[1:-1]:
            if not re.fullmatch(r"        \S.*;", line):
                raise Unsupported(f"unrecognized instruction: {line}")
            ins.append(line.strip())
        if not ins:
            raise Unsupported("empty block")
        targets = tuple(map(int, re.findall(r"\bbb(\d+)\b", ins[-1])))
        shape = re.sub(r"\bbb\d+\b", "@", " ".join(ins))
        graph[int(head[1])] = (bool(head[2]), shape, targets)
    return graph


def validate_graph(name, graph, grammar):
    # The decoder consumes all operand and terminator templates, including unwinds.
    if set(graph) != set(grammar):
        raise Unsupported(f"{name}: unclassified basic block")
    for n, (cleanup, shape, targets) in graph.items():
        wanted_cleanup, wanted_shape = grammar[n]
        if cleanup != wanted_cleanup or shape != wanted_shape:
            raise Unsupported(f"{name} bb{n}: unsupported operands or operation: {shape}")
        for target in targets:
            if target not in graph:
                raise Unsupported(f"{name} bb{n}: missing successor {target}")
        if cleanup and any(not graph[t][0] for t in targets):
            raise Unsupported(f"{name} bb{n}: cleanup re-enters normal execution")
        if not cleanup and "unwind: @" in shape:
            if not graph[targets[-1]][0]:
                raise Unsupported(f"{name} bb{n}: unwind into normal execution")
            normal = targets[:-1]
        else:
            normal = () if cleanup else targets
        if any(graph[t][0] for t in normal):
            raise Unsupported(f"{name} bb{n}: normal edge into cleanup")
    return graph


def record_layouts(mir):
    used = {
        "Core": {"instance": 3, "keys": 6, "now": 12, "out": 13, "height": 20, "view": 21,
                 "cfg": 22, "safety": 32, "t_lastvote": 39, "mine": 40, "retx": 41,
                 "high_pqc": 56, "high_tc": 57, "exec": 61, "pm": 64, "local": 2},
        "SafetyRecord": {"prepare": 7, "prepare_signature": 8, "lock": 10, "high_tc": 11},
        "RecordedVote": {"view": 0, "block_hash": 1, "result": 2},
        "Me": {"slot": 0, "index": 1}, "Mine": {"prepare": 1, "commit": 2},
        "HeightConfig": {"epoch": 0},
        "machine::LocalKey": {"signer": 1}, "LocalParams": {"rebroadcast_interval": 4},
    }
    for typ, projected in used.items():
        layout = fields(mir, typ)
        if any(layout.get(k) != ordinal for k, ordinal in projected.items()):
            raise Unsupported(f"{typ}: signing projection changed")


def lean_if(pred, yes, no):
    if yes == no:
        return yes
    if yes == "true" and no == "false":
        return pred
    def nest(s):
        return s.replace("\n", "\n  ")
    return f"(if {pred} then\n  {nest(yes)}\nelse\n  {nest(no)})"


def walk_normal(name, graph, execute, start):
    """Symbolically follow actual normal return/switch successors, rejecting unmodelled PCs."""
    def visit(pc, state, seen):
        if pc in seen or graph[pc][0]:
            raise Unsupported(f"{name}: unexpected loop or cleanup bb{pc}")
        _, shape, targets = graph[pc]
        def go(edge, continuation=state):
            if edge >= len(targets):
                raise Unsupported(f"{name}: missing normal successor bb{pc}")
            return visit(targets[edge], continuation, seen | {pc})
        return execute(pc, state, go, shape)
    return visit(0, start, frozenset())




# Instruction schemas for the record, cache, persistence and routing transducers.
# Targets are decoded and used by the evaluator below. Pinning the register CFG
# also prevents an unsupported jump from reading an uninitialized MIR local.
RECORD_GRAMMAR = r"""
record
0 3,2,1 _5 = copy (_4.0: types::Hash32); _6 = copy (_4.1: types::Hash32); _8 = discriminant(_3); switchInt(move _8) -> [0: @, 1: @, otherwise: @];
1 - unreachable;
2 4 _7 = SigningKind::Commit; goto -> @;
3 4 _7 = SigningKind::Prepare; goto -> @;
4 76 _10 = &((*_1).3: types::Hash32); _124 = no_retag copy (((*_1).22: types::HeightConfig).0: std::boxed::Box<types::EpochConfig>); _127 = copy (_124.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _140 = copy _127 as *const () (PtrToPtr); _141 = copy _140 as usize (Transmute); _142 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _143 = BitAnd(copy _141, copy _142); _144 = Eq(copy _143, const 0_usize); assert(copy _144, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _141) -> [success: @, unwind unreachable];
5 6,72 _18 = &_3; _19 = const machine::votes::<impl machine::Core>::record_vote::promoted[1]; _17 = <VoteKind as PartialEq>::eq(move _18, move _19) -> [return: @, unwind: @];
6 51,7 switchInt(move _17) -> [0: @, otherwise: @];
7 8,72 _23 = &((*_1).32: Option<safety::SafetyRecord>); _22 = Option::<SafetyRecord>::as_ref(move _23) -> [return: @, unwind: @];
8 9,72 _25 = &((*_1).21: u64); _26 = &_5; _27 = &_6; _24 = @cache_filter { self: move _25, bh: move _26, result: move _27 }; _21 = Option::<&SafetyRecord>::filter::<@cache_filter>(move _22, move _24) -> [return: @, unwind: @];
9 10,72 _20 = Option::<&SafetyRecord>::and_then::<Signature, @cache_get>(move _21, const ZeroSized: @cache_get) -> [return: @, unwind: @];
10 11,12,1 _28 = discriminant(_20); switchInt(move _28) -> [1: @, 0: @, otherwise: @];
11 57 _29 = copy ((_20 as Some).0: types::Signature); _16 = copy _29; goto -> @;
12 13,72 _34 = &((*_1).61: std::collections::BTreeMap<types::Hash32, machine::ExecState>); _35 = &_5; _33 = BTreeMap::<Hash32, ExecState>::get::<Hash32>(move _34, copy _35) -> [return: @, unwind: @];
13 14,72 _32 = <Option<&ExecState> as Try>::branch(move _33) -> [return: @, unwind: @];
14 15,16,1 _36 = discriminant(_32); switchInt(move _36) -> [0: @, 1: @, otherwise: @];
15 17,72 _37 = copy ((_32 as Continue).0: &machine::ExecState); _31 = <ExecState as Clone>::clone(copy _37) -> [return: @, unwind: @];
16 80,72 _0 = <Option<Vote> as FromResidual<Option<Infallible>>>::from_residual(const Option::<Infallible>::None) -> [return: @, unwind: @];
17 18,19 _38 = discriminant(_31); switchInt(move _38) -> [1: @, otherwise: @];
18 20,71 _30 = move ((_31 as Valid).0: prepare_admission::ExecutionAdmission); _42 = &_30; _41 = ExecutionAdmission::result(move _42) -> [return: @, unwind: @];
19 68 _0 = Option::<Vote>::None; goto -> @;
20 21,71 _40 = &_41; _43 = &_6; _39 = <Hash32 as PartialEq>::ne(move _40, move _43) -> [return: @, unwind: @];
21 23,22 switchInt(move _39) -> [0: @, otherwise: @];
22 67 _0 = Option::<Vote>::None; goto -> @;
23 75 _45 = copy ((*_1).3: types::Hash32); _125 = no_retag copy (((*_1).22: types::HeightConfig).0: std::boxed::Box<types::EpochConfig>); _128 = copy (_125.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _135 = copy _128 as *const () (PtrToPtr); _136 = copy _135 as usize (Transmute); _137 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _138 = BitAnd(copy _136, copy _137); _139 = Eq(copy _138, const 0_usize); assert(copy _139, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _136) -> [success: @, unwind unreachable];
24 25,70 _52 = &_53; _51 = <Vec<Hash32> as Deref>::deref(move _52) -> [return: @, unwind: @];
25 26,70 _55 = &_6; _50 = core::slice::<impl [Hash32]>::contains(copy _51, copy _55) -> [return: @, unwind: @];
26 29,27 switchInt(move _50) -> [0: @, otherwise: @];
27 28,71 drop(_53) -> [return: @, unwind: @];
28 31 _49 = const true; goto -> @;
29 30,71 drop(_53) -> [return: @, unwind: @];
30 31 _49 = const false; goto -> @;
31 32,71 _44 = PrepareSigningRequest { instance: move _45, epoch: move _46, height: move _47, view: move _48, block_hash: copy _5, result: copy _6, certified: move _49 }; _62 = &((*_1).6: Vec<machine::LocalKey>); _61 = <Vec<machine::LocalKey> as Deref>::deref(move _62) -> [return: @, unwind: @];
32 33,71 _63 = copy (_2.0: usize); _60 = core::slice::<impl [machine::LocalKey]>::get::<usize>(copy _61, move _63) -> [return: @, unwind: @];
33 34,71 _59 = <Option<&machine::LocalKey> as Try>::branch(move _60) -> [return: @, unwind: @];
34 35,36,1 _64 = discriminant(_59); switchInt(move _64) -> [0: @, 1: @, otherwise: @];
35 37,71 _65 = copy ((_59 as Continue).0: &machine::LocalKey); _58 = &((*_65).1: Option<std::sync::Arc<dyn crypto::Signer>>); _57 = Option::<Arc<dyn Signer>>::as_ref(move _58) -> [return: @, unwind: @];
36 81,71 _0 = <Option<Vote> as FromResidual<Option<Infallible>>>::from_residual(const Option::<Infallible>::None) -> [return: @, unwind: @];
37 38,71 _56 = <Option<&Arc<dyn Signer>> as Try>::branch(move _57) -> [return: @, unwind: @];
38 39,40,1 _66 = discriminant(_56); switchInt(move _66) -> [0: @, 1: @, otherwise: @];
39 41,71 _67 = copy ((_56 as Continue).0: &std::sync::Arc<dyn crypto::Signer>); _69 = <Arc<dyn Signer> as Deref>::deref(copy _67) -> [return: @, unwind: @];
40 82,71 _0 = <Option<Vote> as FromResidual<Option<Infallible>>>::from_residual(const Option::<Infallible>::None) -> [return: @, unwind: @];
41 42,71 _70 = &_44; _71 = &_30; _68 = <dyn Signer as Signer>::sign_prepare(copy _69, copy _70, copy _71) -> [return: @, unwind: @];
42 44,43,1 _72 = discriminant(_68); switchInt(move _72) -> [0: @, 1: @, otherwise: @];
43 45,71 _74 = copy ((_68 as Err).0: crypto::SigningError); _77 = copy _7; _78 = copy ((*_1).20: u64); _79 = copy ((*_1).21: u64); _76 = LocalFault::SigningFailed { kind: move _77, height: move _78, view: move _79, error: copy _74 }; _75 = Core::local_fault(copy _1, move _76) -> [return: @, unwind: @];
44 46,71 _73 = copy ((_68 as Ok).0: types::Signature); _80 = Option::<Signature>::Some(copy _73); _83 = &mut ((*_1).32: Option<safety::SafetyRecord>); _82 = Option::<SafetyRecord>::as_mut(move _83) -> [return: @, unwind: @];
45 67 _0 = Option::<Vote>::None; goto -> @;
46 47,71 _81 = <Option<&mut SafetyRecord> as Try>::branch(move _82) -> [return: @, unwind: @];
47 48,49,1 _84 = discriminant(_81); switchInt(move _84) -> [0: @, 1: @, otherwise: @];
48 50,71 _85 = move ((_81 as Continue).0: &mut safety::SafetyRecord); ((*_85).8: Option<types::Signature>) = move _80; _86 = Core::persist(copy _1) -> [return: @, unwind: @];
49 83,71 _0 = <Option<Vote> as FromResidual<Option<Infallible>>>::from_residual(const Option::<Infallible>::None) -> [return: @, unwind: @];
50 57,72 _16 = copy _73; drop(_30) -> [return: @, unwind: @];
51 52,72 _89 = copy (_2.0: usize); _90 = copy _7; _91 = copy ((*_1).20: u64); _92 = copy ((*_1).21: u64); _94 = &_9; _93 = <Vec<u8> as Deref>::deref(copy _94) -> [return: @, unwind: @];
52 53,72 _88 = Core::sign(copy _1, move _89, move _90, move _91, move _92, copy _93) -> [return: @, unwind: @];
53 54,72 _87 = <Option<Signature> as Try>::branch(move _88) -> [return: @, unwind: @];
54 55,56,1 _95 = discriminant(_87); switchInt(move _95) -> [0: @, 1: @, otherwise: @];
55 57 _96 = copy ((_87 as Continue).0: types::Signature); _16 = copy _96; goto -> @;
56 84,72 _0 = <Option<Vote> as FromResidual<Option<Infallible>>>::from_residual(const Option::<Infallible>::None) -> [return: @, unwind: @];
57 74 _98 = copy ((*_1).3: types::Hash32); _126 = no_retag copy (((*_1).22: types::HeightConfig).0: std::boxed::Box<types::EpochConfig>); _129 = copy (_126.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _130 = copy _129 as *const () (PtrToPtr); _131 = copy _130 as usize (Transmute); _132 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _133 = BitAnd(copy _131, copy _132); _134 = Eq(copy _133, const 0_usize); assert(copy _134, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _131) -> [success: @, unwind unreachable];
58 60 _106 = Option::<Vote>::Some(copy _97); (((*_1).40: machine::Mine).2: Option<message::Vote>) = move _106; goto -> @;
59 60 _105 = Option::<Vote>::Some(copy _97); (((*_1).40: machine::Mine).1: Option<message::Vote>) = move _105; goto -> @;
60 61,72 _108 = copy ((*_1).12: u64); _107 = Option::<u64>::Some(move _108); ((*_1).39: Option<u64>) = move _107; _110 = &((*_1).64: pacemaker::Pacemaker); _111 = copy ((*_1).21: u64); _109 = Pacemaker::t_retx(move _110, move _111) -> [return: @, unwind: @];
61 62,72 _115 = copy ((*_1).12: u64); _117 = copy (((*_1).2: api::LocalParams).4: u64); _116 = retransmit_spacing(const 1_u32, copy _109, move _117) -> [return: @, unwind: @];
62 63,72 _114 = core::num::<impl u64>::saturating_add(move _115, move _116) -> [return: @, unwind: @];
63 64,72 _118 = copy ((*_1).12: u64); _113 = Retx { next: move _114, k: const 1_u32, sent: move _118 }; _112 = Option::<Retx>::Some(move _113); _121 = &_3; _122 = const machine::votes::<impl machine::Core>::record_vote::promoted[0]; _120 = <VoteKind as PartialEq>::eq(move _121, move _122) -> [return: @, unwind: @];
64 65,72 _119 = <usize as From<bool>>::from(move _120) -> [return: @, unwind: @];
65 66,72 _123 = Lt(copy _119, const 2_usize); assert(move _123, "index out of bounds: the length is {} but the index is {}", const 2_usize, copy _119) -> [success: @, unwind: @];
66 69 ((*_1).41: [Option<machine::Retx>; 2])[_119] = move _112; _0 = Option::<Vote>::Some(copy _97); drop(_9) -> [return: @, unwind continue];
67 68,72 drop(_30) -> [return: @, unwind: @];
68 69 drop(_9) -> [return: @, unwind continue];
69 - return;
!70 71 drop(_53) -> [return: @, unwind terminate(cleanup)];
!71 72 drop(_30) -> [return: @, unwind terminate(cleanup)];
!72 73 drop(_9) -> [return: @, unwind terminate(cleanup)];
!73 - resume;
74 79 _156 = copy _129 as *const () (PtrToPtr); _157 = copy _156 as usize (Transmute); _158 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _159 = Eq(copy _157, const 0_usize); _160 = BitAnd(copy _159, copy _158); _161 = Not(copy _160); assert(copy _161, "null pointer dereference occurred") -> [success: @, unwind unreachable];
75 78 _150 = copy _128 as *const () (PtrToPtr); _151 = copy _150 as usize (Transmute); _152 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _153 = Eq(copy _151, const 0_usize); _154 = BitAnd(copy _153, copy _152); _155 = Not(copy _154); assert(copy _155, "null pointer dereference occurred") -> [success: @, unwind unreachable];
76 77 _145 = copy _127 as *const () (PtrToPtr); _146 = copy _145 as usize (Transmute); _147 = Eq(copy _146, const 0_usize); _148 = BitAnd(copy _147, const true); _149 = Not(copy _148); assert(copy _149, "null reference produced") -> [success: @, unwind unreachable];
77 5 _11 = &((*_127).1: types::EpochId); _12 = copy ((*_1).20: u64); _13 = copy ((*_1).21: u64); _14 = &_5; _15 = &_6; _9 = vote_preimage(copy _3, copy _10, copy _11, move _12, move _13, copy _14, copy _15) -> [return: @, unwind continue];
78 24,71 _46 = copy ((*_128).1: types::EpochId); _47 = copy ((*_1).20: u64); _48 = copy ((*_1).21: u64); _54 = &(*_1); _53 = proposal::<impl Core>::certified_results(move _54, copy _5) -> [return: @, unwind: @];
79 59,58,1 _99 = copy ((*_129).1: types::EpochId); _100 = copy ((*_1).20: u64); _101 = copy ((*_1).21: u64); _102 = copy (_2.1: u32); _103 = copy _16; _97 = Vote { kind: copy _3, instance: move _98, epoch: move _99, height: move _100, view: move _101, block_hash: copy _5, result: copy _6, signer: move _102, sig: move _103 }; _104 = discriminant(_3); switchInt(move _104) -> [0: @, 1: @, otherwise: @];
80 68 goto -> @;
81 67 goto -> @;
82 67 goto -> @;
83 67 goto -> @;
84 68 goto -> @;
cast
0 1 _5 = copy (_4.0: types::Hash32); _6 = copy (_4.1: types::Hash32); _8 = (copy _5, copy _6); _7 = votes::<impl Core>::record_vote(copy _1, copy _2, copy _3, move _8) -> [return: @, unwind continue];
1 2,4,5 _9 = discriminant(_7); switchInt(move _9) -> [1: @, 0: @, otherwise: @];
2 3 _10 = copy ((_7 as Some).0: message::Vote); _12 = &_10; _11 = votes::<impl Core>::route(copy _1, copy _12) -> [return: @, unwind continue];
3 4 _14 = &_10; _13 = votes::<impl Core>::pool_insert(copy _1, copy _14) -> [return: @, unwind continue];
4 - return;
5 - unreachable;
persist
0 1 _3 = &mut ((*_1).32: Option<safety::SafetyRecord>); _2 = Option::<SafetyRecord>::as_mut(move _3) -> [return: @, unwind continue];
1 2,7,8 _4 = discriminant(_2); switchInt(move _4) -> [1: @, 0: @, otherwise: @];
2 3 _5 = move ((_2 as Some).0: &mut safety::SafetyRecord); _7 = &mut ((*_5).10: Option<message::Qc>); _8 = &((*_1).56: Option<message::Qc>); _6 = <Option<Qc> as Clone>::clone_from(move _7, copy _8) -> [return: @, unwind continue];
3 4 _10 = &mut ((*_5).11: Option<message::TimeoutCert>); _11 = &((*_1).57: Option<message::TimeoutCert>); _9 = <Option<TimeoutCert> as Clone>::clone_from(move _10, copy _11) -> [return: @, unwind continue];
4 5 _13 = &mut ((*_1).13: Vec<api::Action>); _17 = &(*_5); _16 = <SafetyRecord as Clone>::clone(move _17) -> [return: @, unwind continue];
5 6 _15 = Box::<SafetyRecord>::new(move _16) -> [return: @, unwind continue];
6 7 _14 = Action::PersistSafety(move _15); _12 = Vec::<Action>::push(move _13, move _14) -> [return: @, unwind continue];
7 - return;
8 - unreachable;
cache_filter
0 1 _5 = no_retag copy (*_2); _3 = copy ((*_5).7: Option<safety::RecordedVote>); _6 = no_retag copy (_1.0: &u64); _7 = no_retag copy (_1.1: &types::Hash32); _8 = no_retag copy (_1.2: &types::Hash32); _4 = @cache_match { self: copy _6, bh: copy _7, result: copy _8 }; _0 = Option::<RecordedVote>::is_some_and::<@cache_match>(move _3, move _4) -> [return: @, unwind continue];
1 - return;
cache_match
0 4,1 _4 = copy (_2.0: u64); _9 = no_retag copy (_1.0: &u64); _5 = copy (*_9); _3 = Eq(move _4, move _5); switchInt(move _3) -> [0: @, otherwise: @];
1 2 _7 = &(_2.1: types::Hash32); _10 = no_retag copy (_1.1: &types::Hash32); _6 = <Hash32 as PartialEq>::eq(move _7, copy _10) -> [return: @, unwind continue];
2 4,3 switchInt(move _6) -> [0: @, otherwise: @];
3 5 _8 = &(_2.2: types::Hash32); _11 = no_retag copy (_1.2: &types::Hash32); _0 = <Hash32 as PartialEq>::eq(move _8, copy _11) -> [return: @, unwind continue];
4 5 _0 = const false; goto -> @;
5 - return;
cache_get
0 - _0 = copy ((*_2).8: Option<types::Signature>); return;
cfg_dead
0 - _0 = copy ((*_2).7: Option<safety::RecordedVote>); return;
phase_eq
0 - _3 = discriminant((*_1)); _4 = discriminant((*_2)); _0 = Eq(copy _3, copy _4); return;
is_commit
0 - _1 = VoteKind::Commit; _0 = &_1; return;
is_prepare
0 - _1 = VoteKind::Prepare; _0 = &_1; return;
"""



def generate_snapshot_clone(mir):
    """Decode every block of SafetyRecord::clone into the queued snapshot projection.

    Treat the individual named field Clone primitives as value-preserving on normal
    return. Follow the register supplying each aggregate member; the opaque "other"
    component can be carried forward only when *all* of its constituent fields match.
    """
    item = reader.method(mir, "crates/iroha_sumeragi/src/safety.rs", "clone",
                         "(_1: &SafetyRecord) -> SafetyRecord")
    graph = record_graph(item[item.index("\n"):-2], {})
    layout = {ordinal: field for field, ordinal in fields(mir, "SafetyRecord").items()}
    expected = {
        "instance": "types::Hash32", "epoch": "types::EpochId", "key": "types::PublicKey",
        "height": "u64", "parent_commit_qc": "Option<message::Qc>",
        "proposal": "Option<safety::RecordedProposal>", "proposal_signature": "Option<types::Signature>",
        "prepare": "Option<safety::RecordedVote>", "prepare_signature": "Option<types::Signature>",
        "timeout": "Option<safety::RecordedTimeout>", "lock": "Option<message::Qc>",
        "high_tc": "Option<message::TimeoutCert>",
    }
    def require(condition, reason):
        if not condition:
            raise Unsupported(f"SafetyRecord::clone: {reason}")
    require(set(layout.values()) == set(expected), "changed record members")
    require(set(graph) == set(range(18)), "unexpected basic block set")

    # The first three field clones cannot require dropping an earlier field.
    # Subsequent unwinds enter exactly the destructor chain emitted by rustc.
    unwinds = [None, None, None, 16, 15, 14, 14, 14, 14, 13, 12]
    refs, values = {}, {}
    for pc, unwind in enumerate(unwinds):
        cleanup, shape, successors = graph[pc]
        want_edges = (pc + 1,) if unwind is None else (pc + 1, unwind)
        require(not cleanup and successors == want_edges, f"changed successors at bb{pc}")
        ops = shape.removesuffix(";").split("; ")
        for op in ops[:-1]:
            if m := re.fullmatch(r"(_\d+) = &\(\(\*_1\)\.(\d+): (.+)\)", op):
                dst, index, typ = m.groups()
                field = layout.get(int(index))
                require(field is not None and expected[field] == typ, f"unknown source at bb{pc}: {op}")
                require(dst not in refs and dst not in values, f"reassigned local {dst}")
                refs[dst] = field
            elif m := re.fullmatch(r"(_\d+) = copy \(\*(_\d+)\)", op):
                dst, ref = m.groups()
                require(ref in refs and expected[refs[ref]] == "u64", f"unsupported copy at bb{pc}: {op}")
                require(dst not in values and dst not in refs, f"reassigned local {dst}")
                values[dst] = refs[ref]
            else:
                raise Unsupported(f"SafetyRecord::clone bb{pc}: {op}")
        call = re.fullmatch(r"(_\d+) = <(.+) as Clone>::clone\(copy (_\d+)\) -> "
                            r"\[return: @, (unwind continue|unwind: @)\]", ops[-1])
        require(call is not None, f"unknown field operation at bb{pc}: {ops[-1]}")
        dst, owner, ref, handler = call.groups()
        require(ref in refs and dst not in values and dst not in refs, f"bad call local at bb{pc}")
        field = refs[ref]
        require(owner == re.sub(r"(?:types|safety|message)::", "", expected[field]),
                f"wrong Clone receiver at bb{pc}")
        require(handler == ("unwind continue" if unwind is None else "unwind: @"),
                f"wrong unwind at bb{pc}")
        values[dst] = field

    cleanup, shape, successors = graph[11]
    aggregate = re.fullmatch(r"_0 = SafetyRecord \{ (.+) \}; return;", shape)
    require(not cleanup and successors == () and aggregate is not None, "bad aggregate/return")
    sources = {}
    for binding in aggregate[1].split(", "):
        m = re.fullmatch(r"(\w+): move (_\d+)", binding)
        require(m is not None and m[1] in expected and m[1] not in sources and m[2] in values,
                f"unknown/duplicate aggregate member {binding}")
        sources[m[1]] = values[m[2]]
    require(sources.keys() == expected.keys(), "incomplete aggregate")
    # The unobserved envelope and the five visible projection types permit only
    # identity field origins in this abstraction. In particular the two signature
    # fields and the two QCs are pairwise type-compatible but semantically distinct.
    for dest, source in sources.items():
        require(dest == source, f"{dest} cloned from {source}")
    for pc, field in enumerate(("lock", "timeout", "proposal", "parent_commit_qc", "key"), 12):
        cleanup, shape, successors = graph[pc]
        drop = re.fullmatch(r"drop\((_\d+)\) -> \[return: @, unwind terminate\(cleanup\)\];", shape)
        require(cleanup and successors == (pc + 1,) and drop is not None and
                values.get(drop[1]) == field, f"unsupported cleanup bb{pc}")
    require(graph[17] == (True, "resume;", ()), "unsupported cleanup return")
    visible = {"prepare": "prepare", "prepare_signature": "signature", "lock": "lock",
               "timeout": "timeout", "high_tc": "highTc"}
    result = ", ".join("r." + visible[sources[field]] for field in visible)
    return f"""
/-- Copy the retained record into Core::persist's box. Each of its twelve
aggregate operands comes from the corresponding field of the borrowed record. -/
abbrev cloneSnapshot (r : RecordImage) : RecordImage :=
  ⟨{result}, r.other⟩
"""


RECORD_TYPES = """
inductive Phase where | prepare | commit
  deriving DecidableEq, Repr

/-- Projection of the boxed SafetyRecord. other identifies the remaining fields collectively. -/
structure RecordImage where
  prepare : Option PrepareReservation.Vote := none
  signature : Option Nat := none
  lock : Option CommitSelection.Candidate := none
  timeout : Option (Nat × Option Nat) := none
  highTc : Option Nat := none
  other : Nat := 0
  deriving DecidableEq

structure VoteData where
  phase : Phase
  instanceId : Nat
  epoch : Nat
  height : UInt64
  candidate : PrepareReservation.Vote
  deriving DecidableEq

structure OwnVote where
  data : VoteData
  memberIndex : UInt32
  signature : Nat
  deriving DecidableEq

inductive VoteEffect where
  | persist (snapshot : RecordImage)
  | signingFault
  | route (vote : OwnVote)
  | pool (vote : OwnVote)
  deriving DecidableEq

/-- Primitive observations at one height. An execution lookup can be absent, nonvalid,
or valid with an admission. Admission identity and its execution digest are separate. -/
structure RecordInput where
  data : VoteData
  slot : Nat
  memberIndex : UInt32
  safety : Option RecordImage
  high : Option CommitSelection.Candidate
  highTc : Option Nat
  execution : Nat → Option (Option Nat)
  resultOf : Nat → Nat
  certified : Nat → List Nat
  keyPresent : Nat → Bool
  signerPresent : Nat → Bool
  signPrepare : Nat → VoteData → Bool → Nat → Option Nat
  signCommit : Nat → VoteData → Option Nat

structure RecordResult where
  safety : Option RecordImage
  effects : List VoteEffect
  vote : Option OwnVote
  deriving DecidableEq
"""


def record_schemas(mir):
    items, aliases = record_items(mir)
    record_layouts(mir)
    graphs = {}
    for line in RECORD_GRAMMAR.strip().splitlines():
        if line in items:
            name = line
            graphs[name] = {}
            continue
        num, edges, shape = line.split(" ", 2)
        pc = int(num.lstrip("!"))
        targets = tuple(map(int, edges.split(","))) if edges != "-" else ()
        graphs[name][pc] = (num.startswith("!"), shape, targets)
    observed = {}
    for name, body in items.items():
        g = record_graph(body, aliases)
        grammar = graphs[name]
        validate_graph(name, g, {pc: (c, s) for pc, (c, s, _) in grammar.items()})
        for pc, (_, _, targets) in g.items():
            if targets != grammar[pc][2]:
                raise Unsupported(f"{name} bb{pc}: unsupported register control flow")
        observed[name] = g
    return observed


def compile_match(graph):
    def execute(pc, _, go, shape):
        if pc == 0:
            return lean_if("(v.view == c.view)", go(1), go(0))
        if pc == 2:
            return lean_if("(v.value.blockHash == c.value.blockHash)", go(1), go(0))
        if pc == 3:
            return go(0, "(v.value.result == c.value.result)")
        if pc == 4:
            return go(0, "false")
        if pc == 5:
            return _
        if pc == 1:
            return go(0)
        raise Unsupported(f"cache match bb{pc}: {shape}")
    return walk_normal("cache_match", graph, execute, None)


def compile_persist(graph):
    def execute(pc, state, go, shape):
        record, snapshot, effects = state
        if pc == 1:  # Option<&mut SafetyRecord>::Some / None
            return f"match safety with\n  | some r => {go(0, ('r', None, '[]'))}\n  | none => {go(1)}"
        if pc == 2:
            return go(0, ("{ " + record + " with lock := high }", snapshot, effects))
        if pc == 3:
            return go(0, ("{ " + record + " with highTc := tc }", snapshot, effects))
        if pc == 4:  # Clone captures the value here, before boxing.
            return go(0, (record, f"cloneSnapshot ({record})", effects))
        if pc == 6:
            return go(0, (record, snapshot, f"[.persist ({snapshot})]"))
        if pc == 7:
            image = "none" if record is None else f"some ({record})"
            return f"({image}, {effects})"
        if pc in {0, 5}:
            return go(0)
        raise Unsupported(f"persist bb{pc}: {shape}")
    return walk_normal("persist", graph, execute, (None, None, "[]"))


@dataclass(frozen=True)
class VoteRegisters:
    phase: str = ""
    signature: str = ""
    safety: str = "i.safety"
    effects: str = "[]"
    certified: str = ""
    vote: str = "none"


def compile_record(graph):
    # Branch operands refer to the exact register definitions consumed by the instruction
    # schemas above. Byte/epoch identities, non-signing storage and normal returns from
    # projected-away operations are the abstraction boundary. Retx and clocks have no
    # SafetyRecord alias. The fixed retx index is usize::from(bool), hence < 2.
    linear = {
        2, 3, 4, 5, 7, 8, 9, 12, 13, 15, 16, 18, 19, 20, 22, 23, 24, 25, 27,
        29, 31, 32, 33, 35, 36, 37, 39, 40, 41, 44, 45, 46, 49, 51, 52, 53,
        56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 67, 68, 74, 75, 76, 77, 78,
        80, 81, 82, 83, 84,
    }
    def execute(pc, s, go, shape):
        if pc == 0:
            return lean_if("i.data.phase == .prepare", go(0, replace(s, phase="prepare")),
                           go(1, replace(s, phase="commit")))
        if pc == 6:
            return go(1 if s.phase == "prepare" else 0)
        if pc == 10:
            return lean_if("cached.isSome", go(0), go(1))
        if pc == 11:
            return go(0, replace(s, signature="cached.getD 0"))
        if pc == 14:
            return lean_if("lookup.isSome", go(0), go(1))
        if pc == 17:
            return lean_if("lookup.join.isSome", go(0), go(1))
        if pc == 21:
            return lean_if("(i.resultOf admission == c.value.result)", go(0), go(1))
        if pc == 26:
            return lean_if("((i.certified c.value.blockHash).contains c.value.result)", go(1), go(0))
        if pc in {28, 30}:
            return go(0, replace(s, certified="true" if pc == 28 else "false"))
        if pc == 34:
            return lean_if("(i.keyPresent i.slot)", go(0), go(1))
        if pc == 38:
            return lean_if("(i.signerPresent i.slot)", go(0), go(1))
        if pc == 42:
            return lean_if(f"(prepareReply {s.certified}).isSome", go(0), go(1))
        if pc == 43:
            return go(0, replace(s, effects="[.signingFault]"))
        if pc == 47:
            return lean_if("i.safety.isSome", go(0), go(1))
        if pc == 48:
            sig = f"(prepareReply {s.certified}).getD 0"
            captured = f"(persistImage i.high i.highTc (i.safety.map fun r => {{r with signature := some ({sig})}}))"
            return go(0, replace(s, safety=captured + ".1", effects=captured + ".2"))
        if pc == 50:
            return go(0, replace(s, signature=f"(prepareReply {s.certified}).getD 0"))
        if pc == 54:
            return lean_if("commitReply.isSome", go(0), go(1))
        if pc == 55:
            return go(0, replace(s, signature="commitReply.getD 0"))
        if pc == 79:
            return go(0 if s.phase == "prepare" else 1)
        if pc == 66:
            if not s.signature:
                raise Unsupported("returned vote lacks signature")
            return go(0, replace(s, vote=f"some ⟨i.data, i.memberIndex, {s.signature}⟩"))
        if pc == 69:
            return f"⟨{s.safety}, {s.effects}, {s.vote}⟩"
        if pc in linear:
            return go(0)
        raise Unsupported(f"record_vote bb{pc}: {shape}")
    return walk_normal("record_vote", graph, execute, VoteRegisters())


def compile_cast(graph):
    def execute(pc, state, go, shape):
        if pc == 1:
            return f"match recorded.vote with\n  | some v => {go(0)}\n  | none => {go(1)}"
        if pc == 2:
            return go(0, [*state, ".route v"])
        if pc == 3:
            return go(0, [*state, ".pool v"])
        if pc == 4:
            return "recorded.effects" + (" ++ [" + ", ".join(state) + "]" if state else "")
        if pc == 0:
            return go(0)
        raise Unsupported(f"cast_vote bb{pc}: {shape}")
    return walk_normal("cast_vote", graph, execute, [])


def indent_body(expression):
    return expression.replace("\n", "\n  ")


def generate_record(mir):
    g = record_schemas(mir)
    return RECORD_TYPES + generate_snapshot_clone(mir) + f"""
def cacheMatches (v c : PrepareReservation.Vote) : Bool :=
  {indent_body(compile_match(g['cache_match']))}

def retained (i : RecordInput) : Option Nat := do
  let r ← i.safety
  let v ← r.prepare
  guard (cacheMatches v i.data.candidate)
  r.signature

def persistImage (high : Option CommitSelection.Candidate) (tc : Option Nat)
    (safety : Option RecordImage) : Option RecordImage × List VoteEffect :=
  {compile_persist(g['persist'])}

def recordVote (i : RecordInput) : RecordResult :=
  let c := i.data.candidate
  let cached := retained i
  let lookup := i.execution c.value.blockHash
  let admission := lookup.join.getD 0
  let prepareReply := fun certified => i.signPrepare i.slot i.data certified admission
  let commitReply := i.signCommit i.slot i.data
  {indent_body(compile_record(g['record']))}

/-- Calls to route and pool_insert on the normal continuation of record_vote.
Effects internal to these two calls lie beyond this observation. -/
def castEffects (recorded : RecordResult) : List VoteEffect :=
  {compile_cast(g['cast'])}
"""


# A macro-instruction covers a closed MIR control-flow region. Every local
# operand, callee, successor (including cleanup), and assignment must match.
# Captures supply typed operators, projections, and constants to the Lean
# emitter; an unsupported rewiring requires reviewing the macro instead.
_PREPARE_BODY = (
    """(_1: &mut Core) -> ()
bb0:
_4 = &(*_1);
_3 = Core::signer(move _4) -> [return: bb1, unwind continue];
bb1:
_5 = discriminant(_3);
switchInt(move _5) -> [1: bb2, 0: bb47, otherwise: bb52];
bb2:
_2 = copy ((_3 as Some).0: machine::Me);
_6 = copy ((*_1).21: u64);
_8 = copy ((*_1).33: Option<u64>);
_10 = &_6;
_9 = closure#0 { view: move _10 };
_7 = Option::<u64>::is_some_and::<closure#0>(move _8, move _9) -> [return: bb3, unwind continue];
bb3:
switchInt(move _7) -> [0: bb4, otherwise: bb47];
bb4:
_12 = &((*_1).32: Option<safety::SafetyRecord>);
_11 = Option::<SafetyRecord>::is_none(move _12) -> [return: bb5, unwind continue];
bb5:
switchInt(move _11) -> [0: bb6, otherwise: bb47];
bb6:
_14 = &(((*_1).40: machine::Mine).1: Option<message::Vote>);
_13 = Option::<Vote>::is_some(move _14) -> [return: bb7, unwind continue];
bb7:
switchInt(move _13) -> [0: bb8, otherwise: bb47];
bb8:
_19 = &((*_1).34: Option<machine::Held>);
_18 = Option::<Held>::as_ref(move _19) -> [return: bb9, unwind continue];
bb9:
_21 = &_6;
_20 = closure#1 { view: move _21 };
_17 = Option::<&Held>::filter::<closure#1>(move _18, move _20) -> [return: bb10, unwind continue];
bb10:
_16 = Option::<&Held>::map::<Hash32, closure#2>(move _17, const ZeroSized: closure#2) -> [return: bb11, unwind continue];
bb11:
_22 = discriminant(_16);
switchInt(move _22) -> [1: bb12, 0: bb47, otherwise: bb52];
bb12:
_15 = copy ((_16 as Some).0: types::Hash32);
_24 = &((*_1).60: BTreeMap<types::Hash32, availability::artifact::custody::AvailableBody>);
_25 = &_15;
_23 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _24, copy _25) -> [return: bb13, unwind continue];
bb13:
switchInt(move _23) -> [0: bb47, otherwise: bb14];
bb14:
_29 = &((*_1).61: BTreeMap<types::Hash32, machine::ExecState>);
_30 = &_15;
_28 = BTreeMap::<Hash32, ExecState>::get::<Hash32>(move _29, copy _30) -> [return: bb15, unwind continue];
bb15:
_27 = Option::<&ExecState>::cloned(move _28) -> [return: bb16, unwind continue];
bb16:
_32 = discriminant(_27);
switchInt(move _32) -> [1: bb17, 0: bb51, otherwise: bb52];
bb17:
_31 = discriminant(((_27 as Some).0: machine::ExecState));
switchInt(move _31) -> [1: bb18, otherwise: bb51];
bb18:
_26 = move ((((_27 as Some).0: machine::ExecState) as Valid).0: prepare_admission::ExecutionAdmission);
_76 = discriminant(_27);
switchInt(move _76) -> [1: bb19, 0: bb19, otherwise: bb52];
bb19:
_34 = &_26;
_33 = ExecutionAdmission::result(move _34) -> [return: bb20, unwind: bb49];
bb20:
_38 = &((*_1).32: Option<safety::SafetyRecord>);
_37 = Option::<SafetyRecord>::as_ref(move _38) -> [return: bb21, unwind: bb49];
bb21:
_36 = Option::<&SafetyRecord>::and_then::<RecordedVote, closure#3>(move _37, const ZeroSized: closure#3) -> [return: bb22, unwind: bb49];
bb22:
_40 = &_6;
_41 = &_15;
_42 = &_33;
_39 = closure#4 { view: move _40, bh: move _41, result: move _42 };
_35 = Option::<RecordedVote>::is_some_and::<closure#4>(move _36, move _39) -> [return: bb23, unwind: bb49];
bb23:
switchInt(move _35) -> [0: bb24, otherwise: bb46];
bb24:
_49 = &(*_1);
_48 = proposal::<impl Core>::certified_results(move _49, copy _15) -> [return: bb25, unwind: bb49];
bb25:
_47 = &_48;
_46 = <Vec<Hash32> as Deref>::deref(move _47) -> [return: bb26, unwind: bb48];
bb26:
_45 = core::slice::<impl [Hash32]>::iter(copy _46) -> [return: bb27, unwind: bb48];
bb27:
_44 = &mut _45;
_51 = &_33;
_50 = closure#5 { result: move _51 };
_43 = <std::slice::Iter<'_, Hash32> as Iterator>::any::<closure#5>(move _44, move _50) -> [return: bb28, unwind: bb48];
bb28:
switchInt(move _43) -> [0: bb30, otherwise: bb29];
bb29:
drop(_48) -> [return: bb46, unwind: bb49];
bb30:
drop(_48) -> [return: bb31, unwind: bb49];
bb31:
_53 = &((*_1).37: Option<u64>);
_52 = Option::<u64>::is_none(move _53) -> [return: bb32, unwind: bb49];
bb32:
switchInt(move _52) -> [0: bb34, otherwise: bb33];
bb33:
_55 = copy ((*_1).12: u64);
_54 = Option::<u64>::Some(move _55);
((*_1).37: Option<u64>) = move _54;
goto -> bb34;
bb34:
_57 = &((*_1).24: topology::Round);
_58 = copy (_2.1: u32);
_56 = Round::in_set_a(move _57, move _58) -> [return: bb35, unwind: bb49];
bb35:
switchInt(move _56) -> [0: bb36, otherwise: bb37];
bb36:
_60 = copy ((*_1).35: u8);
_59 = {stageOp}(move _60, const {stageLimit}_u8);
switchInt(move _59) -> [0: bb37, otherwise: bb46];
bb37:
_62 = &mut ((*_1).32: Option<safety::SafetyRecord>);
_61 = Option::<SafetyRecord>::as_mut(move _62) -> [return: bb38, unwind: bb49];
bb38:
_63 = discriminant(_61);
switchInt(move _63) -> [1: bb39, 0: bb43, otherwise: bb52];
bb39:
_64 = move ((_61 as Some).0: &mut safety::SafetyRecord);
_66 = copy ((*_64).7: Option<safety::RecordedVote>);
_68 = &_6;
_67 = closure#6 { view: move _68 };
_65 = Option::<RecordedVote>::is_none_or::<closure#6>(move _66, move _67) -> [return: bb40, unwind: bb49];
bb40:
switchInt(move _65) -> [0: bb42, otherwise: bb41];
bb41:
_69 = Option::<Signature>::None;
((*_64).8: Option<types::Signature>) = move _69;
goto -> bb42;
bb42:
_71 = RecordedVote { view: copy _6, block_hash: copy {storedBlock}, result: copy {storedResult} };
_70 = Option::<RecordedVote>::Some(move _71);
((*_64).7: Option<safety::RecordedVote>) = move _70;
goto -> bb43;
bb43:
_72 = Core::persist(copy _1) -> [return: bb44, unwind: bb49];
bb44:
_74 = VoteKind::Prepare;
_75 = (copy {castBlock}, copy {castResult});
_73 = votes::<impl Core>::cast_vote(copy _1, copy _2, move _74, move _75) -> [return: bb45, unwind: bb49];
bb45:
drop(_26) -> [return: bb47, unwind continue];
bb46:
drop(_26) -> [return: bb47, unwind continue];
bb47:
return;
bb48 (cleanup):
drop(_48) -> [return: bb49, unwind terminate(cleanup)];
bb49 (cleanup):
drop(_26) -> [return: bb50, unwind terminate(cleanup)];
bb50 (cleanup):
resume;
bb51:
_77 = discriminant(_27);
switchInt(move _77) -> [1: bb47, 0: bb47, otherwise: bb52];
bb52:
unreachable;""",
    """(_1: closure#0, _2: u64) -> bool
bb0:
_4 = no_retag copy (_1.0: &u64);
_3 = copy (*_4);
_0 = {fenceOp}(copy _2, move _3);
return;""",
    """(_1: closure#1, _2: &&Held) -> bool
bb0:
_6 = no_retag copy (*_2);
_4 = copy (((*_6).0: message::Proposal).2: u64);
_7 = no_retag copy (_1.0: &u64);
_5 = copy (*_7);
_3 = {heldOp}(move _4, move _5);
switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1:
_0 = const true;
goto -> bb3;
bb2:
_0 = const false;
goto -> bb3;
bb3:
return;""",
    """(_1: closure#2, _2: &Held) -> Hash32
bb0:
_0 = copy ((*_2).1: types::Hash32);
return;""",
    """(_1: closure#3, _2: &SafetyRecord) -> Option<RecordedVote>
bb0:
_0 = copy ((*_2).7: Option<safety::RecordedVote>);
return;""",
    """(_1: closure#4, _2: RecordedVote) -> bool
bb0:
_4 = copy (_2.0: u64);
_12 = no_retag copy (_1.0: &u64);
_5 = copy (*_12);
_3 = {newerOp}(move _4, move _5);
switchInt(move _3) -> [0: bb2, otherwise: bb1];
bb1:
_0 = const true;
goto -> bb8;
bb2:
_7 = copy (_2.0: u64);
_13 = no_retag copy (_1.0: &u64);
_8 = copy (*_13);
_6 = {sameOp}(move _7, move _8);
switchInt(move _6) -> [0: bb4, otherwise: bb3];
bb3:
_10 = &(_2.1: types::Hash32);
_14 = no_retag copy (_1.1: &types::Hash32);
_9 = <Hash32 as PartialEq>::{blockEq}(move _10, copy _14) -> [return: bb5, unwind continue];
bb4:
_0 = const false;
goto -> bb8;
bb5:
switchInt(move _9) -> [0: bb7, otherwise: bb6];
bb6:
_0 = const true;
goto -> bb8;
bb7:
_11 = &(_2.2: types::Hash32);
_15 = no_retag copy (_1.2: &types::Hash32);
_0 = <Hash32 as PartialEq>::{resultEq}(move _11, copy _15) -> [return: bb8, unwind continue];
bb8:
return;""",
    """(_1: &mut closure#5, _2: &Hash32) -> bool
bb0:
_3 = no_retag copy ((*_1).0: &types::Hash32);
_0 = <Hash32 as PartialEq>::{certEq}(copy _2, copy _3) -> [return: bb1, unwind continue];
bb1:
return;""",
    """(_1: closure#6, _2: RecordedVote) -> bool
bb0:
_3 = copy (_2.0: u64);
_5 = no_retag copy (_1.0: &u64);
_4 = copy (*_5);
_0 = {cacheOp}(move _3, move _4);
return;""",
)


def _prepare_operations(mir):
    """Decode the acyclic normal-return projection and its seven closure bodies."""
    import re
    from sumeragi_reducer_mir import Unsupported

    # Slots in the closed-region patterns are rustc projections. Reconstruct
    # their named layouts independently, including same-typed digest/view fields.
    layout = {
        "Core": {"now": 12, "view": 21, "rnd": 24, "safety": 32, "timeout_view": 33,
                 "proposal": 34, "stage": 35, "t_ready": 37, "mine": 40,
                 "blocks": 60, "exec": 61},
        "SafetyRecord": {"prepare": 7, "prepare_signature": 8},
        "RecordedVote": {"view": 0, "block_hash": 1, "result": 2},
        "Mine": {"prepare": 1}, "Me": {"index": 1},
        "Held": {"p": 0, "bh": 1}, "Proposal": {"view": 2},
    }
    for typ, used in layout.items():
        resolved = fields(mir, typ)
        if any(resolved.get(name) != slot for name, slot in used.items()):
            raise Unsupported(f"try_prepare: changed {typ} projection layout")
    header = (r"^fn proposal::<impl at crates/iroha_sumeragi/src/machine/proposal\.rs:"
              r"\d+:\d+: \d+:\d+>::try_prepare(?:::\{closure#(\d+)\})?"
              r"(\([^\n]+) \{\n")
    bodies, closures = {}, {}
    for hit in re.finditer(header, mir, re.M):
        index = int(hit[1]) + 1 if hit[1] is not None else 0
        end = mir.find("\n}", hit.end())
        if index in bodies or end == -1:
            raise Unsupported("try_prepare: missing end or duplicate item")
        abi = hit[2]
        if index:
            identity = re.search(r"\{closure@crates/iroha_sumeragi/src/machine/"
                                 r"proposal\.rs:\d+:\d+: \d+:\d+\}", abi)
            if not identity or identity[0] in closures:
                raise Unsupported("try_prepare: ambiguous compiler closure identity")
            closures[identity[0]] = f"closure#{index-1}"
        bodies[index] = (abi, mir[hit.end():end].splitlines())
    if set(bodies) != set(range(len(_PREPARE_BODY))):
        raise Unsupported("try_prepare: wrong set of closure bodies")

    codes = {}
    for index, expected in enumerate(_PREPARE_BODY):
        abi, lines = bodies[index]
        rows = [abi]
        entered = False
        active = False
        for line in lines:
            if not line.strip():
                continue
            if block := re.fullmatch(r"    (bb\d+(?: \(cleanup\))?): \{", line):
                if active:
                    raise Unsupported("try_prepare: nested basic block")
                rows.append(block[1] + ":")
                entered = active = True
            elif active and line == "    }":
                active = False
            elif active and re.fullmatch(r"        \S.*;", line):
                rows.append(line.strip())
            elif not entered and re.fullmatch(
                    r"\s*(?:debug [^;]+;|let (?:mut )?_\d+: [^;]+;|scope \d+ \{|\})", line):
                continue  # Scope/debug entries and local declarations are not instructions.
            else:
                raise Unsupported(f"try_prepare: unexpected MIR line {line}")
        if active:
            raise Unsupported("try_prepare: unterminated block")
        actual = "\n".join(rows)
        for place, label in closures.items():
            actual = actual.replace(place, label)
        for qualified, short in (("std::option::Option", "Option"),
                                 ("std::collections::BTreeMap", "BTreeMap"),
                                 ("std::vec::Vec", "Vec")):
            actual = actual.replace(qualified, short)
        # Compare complete instructions/terminators. Captured expressions have
        # a finite interpretation below; changing a supported operation produces
        # different executable Lean even when the control-flow graph is fixed.
        if len(actual.splitlines()) != len(expected.splitlines()):
            raise Unsupported(f"try_prepare item {index}: changed instruction or block count")
        for line, template in zip(actual.splitlines(), expected.splitlines()):
            pattern = re.escape(template)
            for name in re.findall(r"\{([A-Za-z]\w*)\}", template):
                pattern = pattern.replace(re.escape("{" + name + "}"), f"(?P<{name}>[A-Za-z0-9_]+)")
            matched = re.fullmatch(pattern, line)
            if not matched:
                raise Unsupported(f"try_prepare item {index}: unexpected MIR instruction {line}")
            codes.update(matched.groupdict())
    return codes


def generate_prepare(mir):
    """Emit the guarded reservation/write/call semantics of Core::try_prepare."""
    from sumeragi_reducer_mir import Unsupported
    code = _prepare_operations(mir)
    ops = {"Eq": "==", "Ne": "!=", "Gt": ">", "Lt": "<", "Ge": "≥", "Le": "≤",
           "eq": "==", "ne": "!="}

    def cmp(name, left, right):
        op = ops.get(code[name])
        if op is None:
            raise Unsupported(f"try_prepare: unsupported comparison {code[name]}")
        if op in ("==", "!="):
            return f"({left} {op} {right})"
        return f"decide ({left} {op} {right})"

    def digest(name):
        d = {"_15": "c.value.blockHash", "_33": "c.value.result"}.get(code[name])
        if d is None:
            raise Unsupported(f"try_prepare: unsupported digest operand {code[name]}")
        return d

    if not code["stageLimit"].isdigit() or not 0 <= int(code["stageLimit"]) < 256:
        raise Unsupported("try_prepare: expected a u8 stage constant")
    stage = cmp("stageOp", "i.stage", code["stageLimit"])
    return f"""
/-- Inputs to the normal-return projection of try_prepare. The lookup `execution`
returns the result of Valid(admission), or none for a miss, Pending or Invalid.
The read-only helper results use the same signer index and held block throughout. -/
structure PrepareInput where
  view : UInt64
  timeout : Option UInt64
  previous : Option PrepareReservation.Vote
  cached : Option Nat
  signer : Option Nat
  hasSafety : Bool
  mine : Bool
  proposal : Option (UInt64 × Nat)
  body : Nat → Bool
  execution : Nat → Option Nat
  certified : Nat → List Nat
  inSetA : Nat → Bool
  stage : UInt8
  ready : Option UInt64
  now : UInt64

inductive PrepCall where
  | persist
  | cast (me : Nat) (candidate : PrepareReservation.Vote)
  deriving DecidableEq, Repr

/-- The retained prepare fields immediately before the cast, the ready-time
write, and the ordered calls. Effects inside the two callees are separate. -/
structure PrepareOut where
  ready : Option UInt64
  previous : Option PrepareReservation.Vote
  cached : Option Nat
  calls : List PrepCall
  deriving DecidableEq, Repr

def prepareFence (previous : Option UInt64) (view : UInt64) : Bool :=
  previous.any fun t => {cmp("fenceOp","t.toNat","view.toNat")}

def prepareConflict (p c : PrepareReservation.Vote) : Bool :=
  {cmp("newerOp","p.view.toNat","c.view.toNat")} ||
    ({cmp("sameOp","p.view.toNat","c.view.toNat")} &&
      ({cmp("blockEq","p.value.blockHash","c.value.blockHash")} ||
       {cmp("resultEq","p.value.result","c.value.result")}))

def prepareNextCache (p : Option PrepareReservation.Vote) (c : PrepareReservation.Vote)
    (cache : Option Nat) : Option Nat :=
  if p.all (fun old => {cmp("cacheOp","old.view","c.view")}) then none else cache

def prepareStored (c : PrepareReservation.Vote) : PrepareReservation.Vote :=
  ⟨c.view, ⟨{digest("storedBlock")}, {digest("storedResult")}⟩⟩

def prepareCastValue (c : PrepareReservation.Vote) : PrepareReservation.Vote :=
  ⟨c.view, ⟨{digest("castBlock")}, {digest("castResult")}⟩⟩

def prepareCandidate (i : PrepareInput) : Option PrepareReservation.Vote := do
  let (w, bh) ← i.proposal
  if !{cmp("heldOp","w","i.view")} || !i.body bh then none else
    let r ← i.execution bh
    return ⟨i.view, ⟨bh, r⟩⟩

def preparePrefix (i : PrepareInput) : Option (Nat × PrepareReservation.Vote) := do
  let me ← i.signer
  if prepareFence i.timeout i.view || !i.hasSafety || i.mine then none else
    let c ← prepareCandidate i
    if i.previous.any (fun p => prepareConflict p c) ||
        (i.certified c.value.blockHash).any (fun e => {cmp("certEq","e","c.value.result")}) then
      none
    else return (me, c)

def prepareStep (i : PrepareInput) : PrepareOut :=
  let unchanged : PrepareOut := ⟨i.ready, i.previous, i.cached, []⟩
  match preparePrefix i with
  | none => unchanged
  | some (me, c) =>
    let ready := i.ready.or (some i.now)
    if !i.inSetA me && {stage} then {{unchanged with ready}} else
      ⟨ready, some (prepareStored c), prepareNextCache i.previous c i.cached,
       [.persist, .cast me (prepareCastValue c)]⟩
"""


def _writer_type(typ):
    """Normalize rustc's qualified and unqualified spellings of domain types."""
    return re.sub(r"\b(?:machine|safety|message|api)::", "", typ).strip()


def _writer_place(place, locals_, layouts):
    """Type a MIR place from the base out, retaining protected ancestor fields."""
    from sumeragi_reducer_mir import Unsupported
    if re.fullmatch(r"_\d+", place):
        if place not in locals_:
            raise Unsupported(f"undeclared MIR local in writer inventory: {place}")
        return locals_[place], set()
    if place.startswith("(*") and place.endswith(")"):
        typ, effects = _writer_place(place[2:-1], locals_, layouts)
        typ = re.sub(r"^(?:&(?:mut )?|\*(?:mut|const) )", "", typ, count=1)
        if typ in layouts:
            effects = effects | {typ + ".*"}
        return typ, effects
    if m := re.fullmatch(r"\((.+)\.(\d+): (.+)\)", place):
        owner, ancestors = _writer_place(m[1], locals_, layouts)
        ancestors.discard(owner + ".*")
        if owner in layouts:
            field = layouts[owner].get(int(m[2]))
            if field is not None:
                ancestors.add(owner + "." + field)
        return _writer_type(m[3]), ancestors
    if m := re.fullmatch(r"\((.+) as (\w+)\)", place):
        _, ancestors = _writer_place(m[1], locals_, layouts)
        return m[2], ancestors
    if m := re.fullmatch(r"(.+)\[_\d+\]", place):
        _, ancestors = _writer_place(m[1], locals_, layouts)
        return "", ancestors
    raise Unsupported(f"unrecognized MIR destination or mutable loan: {place}")


def _writer_name(owner, locals_):
    """Retain method/closure identity without depending on source line numbers."""
    def replacer(match):
        # Inherent Core closures have their owning source module in the path.
        if "/machine/" in match[0]:
            return "Core"
        # Distinguish compiler-derived Clone/decode impls for different ADTs.
        first = locals_.get("_1", "")
        ty = first[1:] if first.startswith("&") else locals_["_0"]
        match_type = re.fullmatch(r"Archived<(\w+)>", ty)
        return match_type[1] if match_type else ty or match[0]
    return re.sub(r"<impl at [^>]+>", replacer, owner)


def writers(mir):
    """Inventory materialized writes, mutable field loans and vote carriers in all MIR functions.

    Mutable loans conservatively include possible callee writes through the loan.
    This is a direct-site inventory, over normal and cleanup blocks, not a
    transitive frame proof for arbitrary callees, interior mutability or raw pointers.
    """
    from sumeragi_reducer_mir import Unsupported

    layouts = {}
    for typ, aggregate, selected in (
        ("Core", "Core", {"safety", "timeout_view", "high_pqc"}),
        ("LocalKey", "machine::LocalKey", {"restore"}),
        ("SafetyRecord", "SafetyRecord", None),
    ):
        layout = fields(mir, aggregate)
        if selected is not None and not selected <= layout.keys():
            raise Unsupported(f"missing tracked field in {aggregate}")
        layouts[typ] = {i: f for f, i in layout.items() if selected is None or f in selected}

    rows = {}
    lines = iter(mir.splitlines())
    for header in lines:
        if not header.startswith("fn "):
            continue
        fn = re.fullmatch(r"fn (.+?)\(((?:_\d+: .*?)?)\) -> (.+) \{", header)
        if not fn:
            raise Unsupported(f"unrecognized MIR function header: {header}")
        locals_ = {"_0": _writer_type(fn[3])}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", fn[2]):
            locals_[m[1]] = _writer_type(m[2])
        effects = set()
        in_block = False
        for line in lines:
            if line == "}":
                break
            if m := re.fullmatch(r" +let (?:mut )?(_\d+): (.+);", line):
                locals_[m[1]] = _writer_type(m[2])
                continue
            if re.fullmatch(r"    bb\d+(?: \(cleanup\))?: \{", line):
                in_block = True
                continue
            if line == "    }":
                in_block = False
            if not in_block:
                continue
            st = line.strip()
            if " = " not in st:
                # All non-assignment forms in the retained functions. Unmodeled
                # writes such as SetDiscriminant, inline asm or deinit fail closed.
                if not re.fullmatch(r"(?:return|resume|unreachable|ConstEvalCounter|"
                                    r"goto -> bb\d+|(?:StorageLive|StorageDead)\(_\d+\)|"
                                    r"(?:switchInt|assert|drop)\(.+\) -> .+);", st):
                    raise Unsupported(f"unknown instruction in writer inventory: {st}")
                continue
            dst, rhs = st.removesuffix(";").split(" = ", 1)
            if not re.fullmatch(r"_\d+", dst):
                _, touched = _writer_place(dst, locals_, layouts)
                effects.update("write " + field for field in touched)

            # Count the creation of a mutable alias even when a library call,
            # closure or copy/reborrow ultimately performs the field write.
            if borrow := re.fullmatch(r"&(?:raw )?mut (.+)", rhs):
                _, loaned = _writer_place(borrow[1], locals_, layouts)
                effects.update("loan " + field for field in loaned
                               if field not in {"Core.*", "LocalKey.*"})

            if cons := re.match(r"(?:(?:machine|message|api|safety)::)?"
                                r"(Core|LocalKey|SafetyRecord|Vote|TimeoutVote|"
                                r"Action::(?:Send|Broadcast)|WireMessage::(?:Vote|Timeout))"
                                r"(?: \{|\()", rhs):
                effects.add("construct " + cons[1])
            if call := re.match(r"(?:votes|timeout)::<impl Core>::"
                                r"(cast_vote|record_vote|build_timeout)\(", rhs):
                effects.add("call " + call[1])
        else:
            raise Unsupported(f"unterminated MIR function: {header}")
        if effects:
            name = _writer_name(fn[1], locals_)
            rows.setdefault(name, set()).update(effects)
    if not rows:
        raise Unsupported("no signing writer or vote constructor in MIR")
    return [f"{name} | {', '.join(sorted(effects))}" for name, effects in sorted(rows.items())]


# Checked MIR tiles. The generated code below walks the actual successors and lowers
# predicates and effects. These operand contracts reject unfamiliar effects, including
# on unwind paths, and certify the SSA operands consumed by each lowering.
_CT_TILES = {
    'sign_timeout': '''(_1: &mut Core, _2: u64) -> ()
0 _71 = const false; | _76 = const false; | _75 = const false; | _74 = const false; | _73 = const false; | _72 = const false; | _5 = &(*_1); | _4 = Core::signer(move _5) -> [return: bb1, unwind continue];
1 _6 = discriminant(_4); | switchInt(move _6) -> [1: bb2, 0: bb40, otherwise: bb56];
2 _3 = copy ((_4 as Some).0: machine::Me); | _11 = &((*_1).32: O<safety::SafetyRecord>); | _10 = O::<SafetyRecord>::as_ref(move _11) -> [return: bb3, unwind continue];
3 _9 = O::<&SafetyRecord>::and_then::<&RecordedTimeout, λ0>(move _10, const ZeroSized: λ0) -> [return: bb4, unwind continue];
4 _13 = &_2; | _12 = λ1 { w: move _13 }; | _8 = O::<&RecordedTimeout>::filter::<λ1>(move _9, move _12) -> [return: bb5, unwind continue];
5 _71 = const true; | _7 = O::<&RecordedTimeout>::cloned(move _8) -> [return: bb6, unwind continue];
6 _16 = &_7; | _15 = O::<RecordedTimeout>::is_some(move _16) -> [return: bb7, unwind: bb55];
7 switchInt(move _15) -> [0: bb9, otherwise: bb8];
8 _18 = &(((*_1).40: machine::Mine).3: O<message::TimeoutVote>); | _17 = O::<TimeoutVote>::as_ref(move _18) -> [return: bb10, unwind: bb55];
9 _14 = const false; | goto -> bb11;
10 _20 = &_2; | _19 = λ2 { w: move _20 }; | _14 = O::<&TimeoutVote>::is_none_or::<λ2>(move _17, move _19) -> [return: bb57, unwind: bb55];
11 _22 = copy ((*_1).21: u64); | _21 = Lt(copy _2, move _22); | switchInt(move _21) -> [0: bb12, otherwise: bb38];
12 _24 = copy ((*_1).33: O<u64>); | _26 = &_2; | _27 = &_14; | _25 = λ3 { w: move _26, retry: move _27 }; | _23 = O::<u64>::is_some_and::<λ3>(move _24, move _25) -> [return: bb13, unwind: bb55];
13 switchInt(move _23) -> [0: bb14, otherwise: bb38];
14 _29 = copy ((*_1).21: u64); | _28 = Gt(copy _2, move _29); | switchInt(move _28) -> [0: bb16, otherwise: bb15];
15 _30 = timeout::<impl Core>::advance_to(copy _1, copy _2, const false) -> [return: bb58, unwind: bb55];
16 _31 = O::<u64>::Some(copy _2); | ((*_1).33: O<u64>) = move _31; | _71 = const false; | _35 = move _7; | _37 = &(*_1); | _36 = λ4 { self: move _37 }; | _39 = &(*_1); | _38 = λ5 { self: move _39 }; | _34 = O::<RecordedTimeout>::map_or_else::<(O<Qc>, ty::Bitmap), λ4, λ5>(move _35, move _36, move _38) -> [return: bb17, unwind: bb55];
17 _76 = const true; | _32 = move (_34.0: O<message::Qc>); | _75 = const true; | _33 = move (_34.1: ty::Bitmap); | _76 = const false; | _41 = move _32; | _40 = O::<Qc>::filter::<λ6>(move _41, const ZeroSized: λ6) -> [return: bb18, unwind: bb52];
18 _74 = const true; | _43 = &mut ((*_1).32: O<safety::SafetyRecord>); | _42 = O::<SafetyRecord>::as_mut(move _43) -> [return: bb19, unwind: bb50];
19 _44 = discriminant(_42); | switchInt(move _44) -> [1: bb20, 0: bb25, otherwise: bb56];
20 _45 = move ((_42 as Some).0: &mut safety::SafetyRecord); | _49 = &_40; | _48 = <O<Qc> as Clone>::clone(move _49) -> [return: bb21, unwind: bb50];
21 _51 = &_33; | _50 = <ty::Bitmap as Clone>::clone(move _51) -> [return: bb22, unwind: bb41];
22 _47 = RecordedTimeout { view: copy _2, high_pqc: move _48, load: move _50 }; | _46 = O::<RecordedTimeout>::Some(move _47); | drop(((*_45).9: O<safety::RecordedTimeout>)) -> [return: bb23, unwind: bb24];
23 ((*_45).9: O<safety::RecordedTimeout>) = move _46; | goto -> bb25;
24! ((*_45).9: O<safety::RecordedTimeout>) = move _46; | goto -> bb50;
25 _52 = Core::persist(copy _1) -> [return: bb26, unwind: bb50];
26 _74 = const false; | _55 = move _40; | _75 = const false; | _56 = move _33; | _54 = timeout::<impl Core>::build_timeout(copy _1, copy _3, copy _2, move _55, move _56) -> [return: bb27, unwind: bb50];
27 _57 = discriminant(_54); | switchInt(move _57) -> [1: bb28, 0: bb29, otherwise: bb56];
28 _73 = const true; | _53 = move ((_54 as Some).0: message::TimeoutVote); | _60 = &_53; | _59 = <TimeoutVote as Clone>::clone(move _60) -> [return: bb30, unwind: bb48];
29 _74 = const false; | _75 = const false; | _76 = const false; | goto -> bb38;
30 _58 = O::<TimeoutVote>::Some(move _59); | drop((((*_1).40: machine::Mine).3: O<message::TimeoutVote>)) -> [return: bb31, unwind: bb32];
31 (((*_1).40: machine::Mine).3: O<message::TimeoutVote>) = move _58; | _62 = &(*_1); | _61 = Core::members_except_me(move _62) -> [return: bb33, unwind: bb48];
32! (((*_1).40: machine::Mine).3: O<message::TimeoutVote>) = move _58; | goto -> bb48;
33 _72 = const true; | _64 = move _61; | _68 = &_53; | _67 = <TimeoutVote as Clone>::clone(move _68) -> [return: bb34, unwind: bb46];
34 _66 = Box::<TimeoutVote>::new(move _67) -> [return: bb35, unwind: bb46];
35 _65 = WireMessage::Timeout(move _66); | _72 = const false; | _63 = Core::broadcast(copy _1, move _64, move _65) -> [return: bb36, unwind: bb46];
36 _72 = const false; | _73 = const false; | _70 = move _53; | _69 = timeout::<impl Core>::timeout_insert(copy _1, move _70) -> [return: bb37, unwind: bb48];
37 _73 = const false; | _74 = const false; | _75 = const false; | _76 = const false; | _71 = const false; | goto -> bb40;
38 switchInt(copy _71) -> [0: bb39, otherwise: bb44];
39 _71 = const false; | goto -> bb40;
40 return;
41! drop(_48) -> [return: bb50, unwind terminate(cleanup)];
42! switchInt(copy _76) -> [0: bb55, otherwise: bb53];
43! resume;
44 drop(_7) -> [return: bb39, unwind continue];
45! drop(_64) -> [return: bb48, unwind terminate(cleanup)];
46! switchInt(copy _72) -> [0: bb48, otherwise: bb45];
47! drop(_53) -> [return: bb50, unwind terminate(cleanup)];
48! switchInt(copy _73) -> [0: bb50, otherwise: bb47];
49! drop(_40) -> [return: bb52, unwind terminate(cleanup)];
50! switchInt(copy _74) -> [0: bb52, otherwise: bb49];
51! drop(_33) -> [return: bb42, unwind terminate(cleanup)];
52! switchInt(copy _75) -> [0: bb42, otherwise: bb51];
53! drop(_32) -> [return: bb55, unwind terminate(cleanup)];
54! drop(_7) -> [return: bb43, unwind terminate(cleanup)];
55! switchInt(copy _71) -> [0: bb43, otherwise: bb54];
56 unreachable;
57 goto -> bb11;
58 goto -> bb16;''',
    'sign_timeout::{closure#0}': '''(_1: λ0, _2: &SafetyRecord) -> O<&RecordedTimeout>
0 _3 = &((*_2).9: O<safety::RecordedTimeout>); | _0 = O::<RecordedTimeout>::as_ref(move _3) -> [return: bb1, unwind continue];
1 return;''',
    'sign_timeout::{closure#1}': '''(_1: λ1, _2: &&RecordedTimeout) -> bool
0 _5 = no_retag copy (*_2); | _3 = copy ((*_5).0: u64); | _6 = no_retag copy (_1.0: &u64); | _4 = copy (*_6); | _0 = Eq(move _3, move _4); | return;''',
    'sign_timeout::{closure#2}': '''(_1: λ2, _2: &TimeoutVote) -> bool
0 _3 = copy ((*_2).3: u64); | _5 = no_retag copy (_1.0: &u64); | _4 = copy (*_5); | _0 = Ne(move _3, move _4); | return;''',
    'sign_timeout::{closure#3}': '''(_1: λ3, _2: u64) -> bool
0 _8 = no_retag copy (_1.0: &u64); | _4 = copy (*_8); | _3 = Gt(copy _2, move _4); | switchInt(move _3) -> [0: bb2, otherwise: bb1];
1 _0 = const true; | goto -> bb5;
2 _9 = no_retag copy (_1.0: &u64); | _6 = copy (*_9); | _5 = Eq(copy _2, move _6); | switchInt(move _5) -> [0: bb4, otherwise: bb3];
3 _10 = no_retag copy (_1.1: &bool); | _7 = copy (*_10); | _0 = Not(move _7); | goto -> bb5;
4 _0 = const false; | goto -> bb5;
5 return;''',
    'sign_timeout::{closure#4}': '''(_1: λ4) -> (O<Qc>, ty::Bitmap)
0 _5 = no_retag copy (_1.0: &machine::Core); | _3 = &((*_5).56: O<message::Qc>); | _2 = <O<Qc> as Clone>::clone(move _3) -> [return: bb1, unwind continue];
1 _6 = no_retag copy (_1.0: &machine::Core); | _4 = Core::current_load(copy _6) -> [return: bb2, unwind: bb3];
2 _0 = (move _2, move _4); | return;
3! drop(_2) -> [return: bb4, unwind terminate(cleanup)];
4! resume;''',
    'sign_timeout::{closure#5}': '''(_1: λ5, _2: RecordedTimeout) -> (O<Qc>, ty::Bitmap)
0 _5 = const false; | _5 = const true; | _5 = const false; | _3 = move (_2.2: ty::Bitmap); | _4 = move (_2.1: O<message::Qc>); | _0 = (move _4, copy _3); | switchInt(copy _5) -> [0: bb1, otherwise: bb2];
1 return;
2 drop((_2.2: ty::Bitmap)) -> [return: bb1, unwind continue];''',
    'sign_timeout::{closure#6}': '''(_1: λ6, _2: &Qc) -> bool
0 _0 = Not(const false); | return;''',
    'build_timeout': '''(_1: &mut Core, _2: Me, _3: u64, _4: O<Qc>, _5: ty::Bitmap) -> O<TimeoutVote>
0 _33 = const false; | _32 = const false; | _33 = const true; | _32 = const true; | _8 = &_4; | _7 = O::<Qc>::as_ref(move _8) -> [return: bb1, unwind: bb17];
1 _6 = O::<&Qc>::map::<u64, λ0>(move _7, const ZeroSized: λ0) -> [return: bb2, unwind: bb17];
2 _10 = &((*_1).3: ty::Hash32); | _30 = no_retag copy (((*_1).22: ty::HeightConfig).0: Box<ty::EpochConfig>); | _34 = copy (_30.0: std::ptr::Unique<ty::EpochConfig>) as *const ty::EpochConfig (BoxDerefTransmute); | _41 = copy _34 as *const () (PtrToPtr); | _42 = copy _41 as usize (Transmute); | _43 = Sub(const <ty::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); | _44 = BitAnd(copy _42, copy _43); | _45 = Eq(copy _44, const 0_usize); | assert(copy _45, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <ty::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _42) -> [success: bb21, unwind unreachable];
3 _16 = copy (_2.0: usize); | _17 = SigningKind::Timeout; | _18 = copy ((*_1).20: u64); | _20 = &_9; | _19 = <Vec<u8> as Deref>::deref(copy _20) -> [return: bb4, unwind: bb14];
4 _15 = Core::sign(copy _1, move _16, move _17, move _18, copy _3, copy _19) -> [return: bb5, unwind: bb14];
5 _14 = <O<Signature> as Try>::branch(move _15) -> [return: bb6, unwind: bb14];
6 _21 = discriminant(_14); | switchInt(move _21) -> [0: bb8, 1: bb9, otherwise: bb7];
7 unreachable;
8 _22 = copy ((_14 as Continue).0: ty::Signature); | _24 = copy ((*_1).3: ty::Hash32); | _31 = no_retag copy (((*_1).22: ty::HeightConfig).0: Box<ty::EpochConfig>); | _35 = copy (_31.0: std::ptr::Unique<ty::EpochConfig>) as *const ty::EpochConfig (BoxDerefTransmute); | _36 = copy _35 as *const () (PtrToPtr); | _37 = copy _36 as usize (Transmute); | _38 = Sub(const <ty::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); | _39 = BitAnd(copy _37, copy _38); | _40 = Eq(copy _39, const 0_usize); | assert(copy _40, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <ty::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _37) -> [success: bb20, unwind unreachable];
9 _0 = <O<TimeoutVote> as FromResidual<O<Infallible>>>::from_residual(const O::<Infallible>::None) -> [return: bb10, unwind: bb14];
10 drop(_9) -> [return: bb11, unwind: bb17];
11 drop(_5) -> [return: bb12, unwind: bb19];
12 drop(_4) -> [return: bb13, unwind continue];
13 return;
14! drop(_9) -> [return: bb17, unwind terminate(cleanup)];
15! resume;
16! drop(_5) -> [return: bb19, unwind terminate(cleanup)];
17! switchInt(copy _32) -> [0: bb19, otherwise: bb16];
18! drop(_4) -> [return: bb15, unwind terminate(cleanup)];
19! switchInt(copy _33) -> [0: bb15, otherwise: bb18];
20 _51 = copy _35 as *const () (PtrToPtr); | _52 = copy _51 as usize (Transmute); | _53 = Ne(const <ty::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); | _54 = Eq(copy _52, const 0_usize); | _55 = BitAnd(copy _54, copy _53); | _56 = Not(copy _55); | assert(copy _56, "null pointer dereference occurred") -> [success: bb23, unwind unreachable];
21 _46 = copy _34 as *const () (PtrToPtr); | _47 = copy _46 as usize (Transmute); | _48 = Eq(copy _47, const 0_usize); | _49 = BitAnd(copy _48, const true); | _50 = Not(copy _49); | assert(copy _50, "null reference produced") -> [success: bb22, unwind unreachable];
22 _11 = &((*_34).1: ty::EpochId); | _12 = copy ((*_1).20: u64); | _13 = &_5; | _9 = tmo_preimage(copy _10, copy _11, move _12, copy _3, copy _6, copy _13) -> [return: bb3, unwind: bb17];
23 _25 = copy ((*_35).1: ty::EpochId); | _26 = copy ((*_1).20: u64); | _33 = const false; | _27 = move _4; | _28 = copy (_2.1: u32); | _32 = const false; | _29 = move _5; | _23 = TimeoutVote { instance: move _24, epoch: move _25, height: move _26, view: copy _3, high_pqc: move _27, signer: move _28, sig: copy _22, load: move _29 }; | _0 = O::<TimeoutVote>::Some(move _23); | drop(_9) -> [return: bb13, unwind: bb17];''',
    'build_timeout::{closure#0}': '''(_1: λ0, _2: &Qc) -> u64
0 _0 = copy ((*_2).4: u64); | return;''',
    'try_commit': '''(_1: &mut Core) -> ()
0 _4 = &(*_1); | _3 = Core::signer(move _4) -> [return: bb1, unwind continue];
1 _5 = discriminant(_3); | switchInt(move _5) -> [1: bb2, 0: bb17, otherwise: bb18];
2 _2 = copy ((_3 as Some).0: machine::Me); | _6 = copy ((*_1).21: u64); | _8 = copy ((*_1).33: O<u64>); | _10 = &_6; | _9 = λ0 { view: move _10 }; | _7 = O::<u64>::is_some_and::<λ0>(move _8, move _9) -> [return: bb3, unwind continue];
3 switchInt(move _7) -> [0: bb4, otherwise: bb17];
4 _12 = &(((*_1).40: machine::Mine).2: O<message::Vote>); | _11 = O::<Vote>::is_some(move _12) -> [return: bb5, unwind continue];
5 switchInt(move _11) -> [0: bb6, otherwise: bb17];
6 _14 = &((*_1).32: O<safety::SafetyRecord>); | _13 = O::<SafetyRecord>::is_none(move _14) -> [return: bb7, unwind continue];
7 switchInt(move _13) -> [0: bb8, otherwise: bb17];
8 _20 = &((*_1).56: O<message::Qc>); | _19 = O::<Qc>::as_ref(move _20) -> [return: bb9, unwind continue];
9 _22 = &_6; | _21 = λ1 { view: move _22 }; | _18 = O::<&Qc>::filter::<λ1>(move _19, move _21) -> [return: bb10, unwind continue];
10 _17 = O::<&Qc>::map::<(Hash32, Hash32), λ2>(move _18, const ZeroSized: λ2) -> [return: bb11, unwind continue];
11 _23 = discriminant(_17); | switchInt(move _23) -> [1: bb12, 0: bb17, otherwise: bb18];
12 _15 = copy (((_17 as Some).0: (ty::Hash32, ty::Hash32)).0: ty::Hash32); | _16 = copy (((_17 as Some).0: (ty::Hash32, ty::Hash32)).1: ty::Hash32); | _25 = &((*_1).24: topology::Round); | _26 = copy (_2.1: u32); | _24 = Round::in_set_a(move _25, move _26) -> [return: bb13, unwind continue];
13 switchInt(move _24) -> [0: bb14, otherwise: bb15];
14 _28 = copy ((*_1).35: u8); | _27 = Lt(move _28, const 1_u8); | switchInt(move _27) -> [0: bb15, otherwise: bb17];
15 _29 = Core::persist(copy _1) -> [return: bb16, unwind continue];
16 _31 = VoteKind::Commit; | _32 = (copy _15, copy _16); | _30 = votes::<impl Core>::cast_vote(copy _1, copy _2, move _31, move _32) -> [return: bb17, unwind continue];
17 return;
18 unreachable;''',
    'try_commit::{closure#0}': '''(_1: λ0, _2: u64) -> bool
0 _4 = no_retag copy (_1.0: &u64); | _3 = copy (*_4); | _0 = Ge(copy _2, move _3); | return;''',
    'try_commit::{closure#1}': '''(_1: λ1, _2: &&Qc) -> bool
0 _6 = no_retag copy (*_2); | _4 = copy ((*_6).4: u64); | _7 = no_retag copy (_1.0: &u64); | _5 = copy (*_7); | _3 = Eq(move _4, move _5); | switchInt(move _3) -> [0: bb2, otherwise: bb1];
1 _0 = const true; | goto -> bb3;
2 _0 = const false; | goto -> bb3;
3 return;''',
    'try_commit::{closure#2}': '''(_1: λ2, _2: &Qc) -> (Hash32, Hash32)
0 _3 = copy ((*_2).5: ty::Hash32); | _4 = copy ((*_2).6: ty::Hash32); | _0 = (move _3, move _4); | return;''',
}


_CT_REL = {"Eq": "==", "Ne": "!=", "Lt": "<", "Le": "≤", "Ge": "≥", "Gt": ">"}
_CT_FIELD = {
    "Core": {"view": 21, "instance": 3, "cfg": 22, "rnd": 24, "height": 20, "stage": 35,
             "mine": 40, "safety": 32, "timeout_view": 33, "high_pqc": 56},
    "Mine": {"commit": 2, "timeout": 3}, "RecordedTimeout": {"view": 0, "high_pqc": 1, "load": 2},
    "SafetyRecord": {"timeout": 9}, "Me": {"index": 1, "slot": 0}, "HeightConfig": {"epoch": 0},
    "Qc": {"view": 4, "block_hash": 5, "result": 6}, "TimeoutVote": {"view": 3},
}


def _ct_require(test, detail):
    if not test:
        raise Unsupported(f"commit/timeout MIR: {detail}")


def _ct_items(mir):
    """Locate complete owner-qualified families and resolve each closure to its local type."""
    sources = {"try_commit": "votes", "sign_timeout": "timeout", "build_timeout": "timeout"}
    found = {}
    for family, owner in sources.items():
        path = f"crates/iroha_sumeragi/src/machine/{owner}.rs"
        pattern = (rf"^fn {owner}::<impl at {re.escape(path)}:\d+:\d+: \d+:\d+>::"
                   rf"({family}(?:::\{{closure#\d+\}})?)(\(.*) \{{$")
        records = {}
        closures = {}
        for m in re.finditer(pattern, mir, re.M):
            name, signature = m.groups()
            _ct_require(name not in records, f"duplicate {name}")
            end = mir.find("\n}", m.end())
            _ct_require(end >= 0, name)
            records[name] = (signature, mir[m.end():end])
            if name != family:
                number = re.search(r"#(\d+)", name)[1]
                cid = re.match(r"\(_1: (\{closure@[^}]+\})", signature)
                _ct_require(cid and cid[1] not in closures, name)
                closures[cid[1]] = f"λ{number}"
        for name, (signature, body) in records.items():
            lines = body.splitlines()
            start = next((i for i, line in enumerate(lines) if line.startswith("    bb")), None)
            _ct_require(start is not None, f"no body {name}")
            for line in lines[:start]:
                _ct_require(not line.strip() or re.fullmatch(
                    r" *(?:debug [^;]+;|let (?:mut )?_\d+: .+;|scope \d+ \{|\})", line),
                    f"{name} declaration {line}")
            graph = {}
            i = start
            while i < len(lines):
                h = re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", lines[i])
                _ct_require(h, f"{name}: {lines[i]}")
                bb = int(h[1])
                _ct_require(bb not in graph, f"duplicate {name} bb{bb}")
                i += 1
                rows = []
                while i < len(lines) and lines[i] != "    }":
                    row = lines[i]
                    _ct_require(re.fullmatch(r"        \S.*;", row), f"{name} bb{bb}: {row}")
                    if not re.fullmatch(r"        Storage(?:Live|Dead)\(_\d+\);", row):
                        rows.append(row.strip())
                    i += 1
                _ct_require(i < len(lines) and rows, f"unfinished {name} bb{bb}")
                graph[bb] = (bool(h[2]), rows)
                i += 1
                while i < len(lines) and not lines[i]:
                    i += 1
            found[name] = (signature, graph, closures)
    _ct_require(found.keys() == _CT_TILES.keys(), "missing or unexpected family member")
    return found


@lru_cache(maxsize=1)
def _ct_checked(mir):
    for ty, used in _CT_FIELD.items():
        actual = fields(mir, ty)
        _ct_require(all(actual.get(k) == v for k, v in used.items()), f"{ty} layout")
    found = _ct_items(mir)
    graphs = {}
    for name, (signature, graph, closures) in found.items():
        def expand(row):
            for full, short in closures.items():
                row = row.replace(short, full)
            for short, full in (("O", "std::option::Option"), ("Vec", "std::vec::Vec"),
                                ("Box", "std::boxed::Box"), ("ty::", "types::")):
                row = re.sub(r"(?<![\w:])" + re.escape(short) + (r"\b" if short != "ty::" else ""), full, row)
            return row.replace("std::boxed::Box::<", "Box::<")

        tile = _CT_TILES[name].splitlines()
        _ct_require(signature == expand(tile[0]), f"{name} signature")
        _ct_require(len(graph) == len(tile)-1, f"{name} block count")
        for line in tile[1:]:
            label, _, operations = line.partition(" ")
            bb = int(label.removesuffix("!"))
            _ct_require(bb in graph and graph[bb][0] == label.endswith("!"), f"{name} bb{bb} kind")
            expected = [expand(op) for op in operations.split(" | ")]
            rows = graph[bb][1]
            _ct_require(len(expected) == len(rows), f"{name} bb{bb} instruction count")
            for row, wanted in zip(rows, expected, strict=True):
                # Relational operators in the voting decisions are inputs to the
                # symbolic evaluator. The same shape with a different relation
                # generates a different formula (and fails --check).
                if name != "build_timeout":
                    match = re.match(r"(_\d+ = )(Eq|Ne|Gt|Ge|Lt|Le)\(", wanted)
                    if match:
                        actual = re.match(r"(_\d+ = )(Eq|Ne|Gt|Ge|Lt|Le)\(", row)
                        _ct_require(actual, f"{name} bb{bb} missing comparison")
                        wanted = wanted[:match.start(2)] + actual[2] + wanted[match.end(2):]
                _ct_require(row == wanted, f"{name} bb{bb}: {row}")
        graphs[name] = {bb: rows for bb, (clean, rows) in graph.items() if not clean}
    return graphs


def _ct_relation(graph, bb, a, b):
    rel = [m[1] for line in graph[bb] if (m := re.match(r"_\d+ = (Eq|Ne|Gt|Ge|Lt|Le)\(", line))]
    _ct_require(len(rel) == 1, f"bb{bb} relational result")
    op = _CT_REL[rel[0]]
    return f"({a} {op} {b})" if op in ("==", "!=") else f"(decide ({a} {op} {b}))"


def _ct_if(p, yes, no):
    if p in ("true", "false") or yes == no:
        return no if p == "false" else yes
    if (yes, no) == ("true", "false"):
        return p
    if (yes, no) == ("false", "true"):
        return f"(!{p})"
    if no == "false":
        return f"({p} && {yes})"
    if yes == "false":
        return f"(!{p} && {no})"
    if yes == "true":
        return f"({p} || {no})"
    return f"(if {p} then {yes} else {no})"


def _ct_walk(graph, start, stops, switches, effects=None):
    """Fold the normal CFG backward. Switch arms use their actual MIR tag/edge.

    Option discriminants are 1/0; the otherwise arm must be unreachable.
    Return expressions at explicit join points make each straight-line
    read/update and each guard independently inspectable in generated Lean.
    """
    def step(bb, path):
        if bb in stops:
            return stops[bb]
        _ct_require(bb not in path and bb in graph, f"missing/recursive successor {bb}")
        rows = graph[bb]
        term = rows[-1]
        follow = lambda n: step(int(n), path | {bb})
        if term.startswith("switchInt("):
            _ct_require(bb in switches, f"uninterpreted switch {bb}")
            targets = dict(re.findall(r"(otherwise|\d+): bb(\d+)", term))
            if "1" in targets:
                _ct_require(graph[int(targets["otherwise"])] == ["unreachable;"], "discriminant default")
            ans = _ct_if(switches[bb], follow(targets.get("1", targets["otherwise"])), follow(targets["0"]))
        elif match := re.search(r" -> (?:bb(\d+);|\[(?:success|return): bb(\d+),)", term):
            ans = follow(match[1] or match[2])
        else:
            raise Unsupported(f"commit/timeout MIR: unmodeled normal exit bb{bb}: {term}")
        if effects:
            for row in reversed(rows):
                op = effects(row)
                if op:
                    ans = f"({op} :: {ans})"
        return ans

    return step(start, set())


def ct_generate(mir):
    graph = _ct_checked(mir)
    cm, tm = graph["try_commit"], graph["sign_timeout"]
    def cl(name, i):
        return graph[f"{name}::{{closure#{i}}}"]
    fence = _ct_relation(cl("try_commit", 0), 0, "t", "v")
    qc_filter = cl("try_commit", 1)
    # Both return assignments precede the shared return terminator.
    qbool = {i: qc_filter[i][0].split("const ")[1][:-1] for i in (1, 2)}
    lock = _ct_walk(qc_filter, 0, qbool, {0: _ct_relation(qc_filter, 0, "q.view", "v")})
    pair = []
    for row in cl("try_commit", 2)[0][:2]:
        idx = int(re.search(r"\)\.(\d+): types::Hash32", row)[1])
        pair.append({5:"q.value.blockHash", 6:"q.value.result"}[idx])
    vote_kind = re.search(r"VoteKind::(\w+);", cm[16][0])[1].lower()
    stage = _ct_relation(cm, 14, "s.stage", "1")
    commit_guard = _ct_walk(cm, 0, {15:"true",17:"false"}, {
        1:"s.signer", 3:"(commitFence s.floor s.view)", 5:"s.hasCommit", 7:"(!s.hasRecord)",
        11:"true", 13:"s.setA", 14:stage})
    commit_effects = _ct_walk(cm, 15, {17:"[]"}, {}, lambda row:
        ".persist s.high" if "= Core::persist(" in row else
        f".cast (.{vote_kind} s.view.val x)" if ">::cast_vote(" in row else None)

    reserved_cmp = _ct_relation(cl("sign_timeout", 1), 0, "r.1", "w")
    mine_cmp = _ct_relation(cl("sign_timeout", 2), 0, "v", "w")
    retry = _ct_walk(tm, 7, {9:"false", 10:f"(s.mine.all fun v => {mine_cmp})"}, {7:"reserved.isSome"})
    tc = cl("sign_timeout", 3)
    timeout_fence = _ct_walk(tc, 0, {1:"true", 3:"(!retry)", 4:"false"}, {
        0:_ct_relation(tc, 0, "t", "w"), 2:_ct_relation(tc, 2, "t", "w")})
    timeout_guard = _ct_walk(tm, 0, {14:"true",38:"false",40:"false"}, {
        1:"s.signer", 7:"reserved.isSome", 11:_ct_relation(tm,11,"w","s.view"),
        13:"(s.floor.any fun t => timeoutFence t w retry)"})
    advances = _ct_walk(tm, 14, {15:"true",16:"false"}, {14:_ct_relation(tm,14,"w","s.view")})
    # The carry fallback is read after advance_to, the reservation before it.
    # The Option::filter predicate has a constant boolean result in production.
    tc_filter = cl("sign_timeout", 6)[0][0]
    always = {"_0 = Not(const false);": True, "_0 = Not(const true);": False}[tc_filter]
    carry = "(reserved.map Prod.snd).getD cell.high" if always else "none"
    # The carried pair (_34) is split into the QC (_32) and the load (_33). The load is cloned
    # into the stored RecordedTimeout and the same local is moved into build_timeout.
    _ct_require("_33 = move (_34.1: types::Bitmap);" in tm[17], "timeout load split")
    _ct_require(any(r.startswith("_50 = <types::Bitmap as Clone>::clone(move _51)") for r in tm[21])
                and "_51 = &_33;" in tm[21], "timeout stored load")
    _ct_require(any("load: move _50 }" in r for r in tm[22]), "timeout record load")
    _ct_require("_56 = move _33;" in tm[26] and any(
        r.startswith("_54 = timeout::<impl Core>::build_timeout(copy _1, copy _3, copy _2, move _55, move _56)")
        for r in tm[26]), "timeout signed load")
    fresh = cl("sign_timeout", 4)
    _ct_require(any("Core::current_load(" in r for r in fresh[1]), "fresh load is current_load")
    kept = cl("sign_timeout", 5)[0]
    _ct_require("_3 = move (_2.2: types::Bitmap);" in kept and "_0 = (move _4, copy _3);" in kept,
                "reserved load is the record's load")
    tmo_ops = {
        "((*_1).33: std::option::Option<u64>) =": ".setFloor w",
        "((*_45).9: std::option::Option<safety::RecordedTimeout>) =": ".store w carried",
        "= Core::persist(": ".persist cell.high",
        ">::build_timeout(": ".build e",
        "(((*_1).40: machine::Mine).3: std::option::Option<message::TimeoutVote>) =": ".remember e",
        "= Core::broadcast(": ".broadcastCall e",
        ">::timeout_insert(": ".poolCall e",
    }
    def timeout_effect(record):
        def read(row):
            for op, effect in tmo_ops.items():
                if op in row:
                    return None if (op == "= Core::persist(" and not record) else effect
            return None
        return read
    def timeout_arm(record, success):
        return _ct_walk(tm, 16, {40:"[]",38:"[]"}, {19:str(record).lower(),27:str(success).lower()},
                        timeout_effect(record))
    tmo = _ct_if("cell.hasRecord",
                 _ct_if("s.signed", timeout_arm(True,True), timeout_arm(True,False)),
                 _ct_if("s.signed", timeout_arm(False,True), timeout_arm(False,False)))
    return f"""
/-- Direct effects, in order, within these calls. The final pool callback may re-enter Core. -/
inductive CTEffect where
  | advance (view : SigningRefinement.View)
  | setFloor (view : SigningRefinement.View)
  | store (view : SigningRefinement.View) (report : Option CommitSelection.Candidate)
  | persist (lock : Option CommitSelection.Candidate)
  | cast (event : Event)
  | build (event : Event)
  | remember (event : Event)
  | broadcastCall (event : Event)
  | poolCall (event : Event)
  deriving DecidableEq

structure CommitInput where
  view : SigningRefinement.View
  floor : Option SigningRefinement.View
  high : Option CommitSelection.Candidate
  signer : Bool
  hasCommit : Bool
  hasRecord : Bool
  setA : Bool
  stage : UInt8

def commitFence (floor : Option SigningRefinement.View) (v : SigningRefinement.View) :=
  floor.any fun t => {fence}

def commitSelect (high : Option CommitSelection.Candidate) (v : SigningRefinement.View) : Option Value :=
  (high.filter fun q => {lock}).map fun q => ⟨{pair[0]}, {pair[1]}⟩

def commitReady (s : CommitInput) : Bool :=
  {commit_guard}

def commitRun (s : CommitInput) : List CTEffect :=
  match commitSelect s.high s.view with
  | none => []
  | some x => if commitReady s then {commit_effects} else []

structure TimeoutCell where
  hasRecord : Bool
  high : Option CommitSelection.Candidate

structure TimeoutInput where
  view : SigningRefinement.View
  floor : Option SigningRefinement.View
  prior : Option (SigningRefinement.View × Option CommitSelection.Candidate)
  mine : Option SigningRefinement.View
  source : TimeoutCell
  /-- Observed signer storage when the external advance_to call returns. -/
  advanced : TimeoutCell
  signer : Bool
  /-- Normal success of the signing primitive in build_timeout. -/
  signed : Bool

def timeoutReserved (s : TimeoutInput) (w : SigningRefinement.View) :=
  if s.source.hasRecord then s.prior.filter (fun r => {reserved_cmp}) else none

def timeoutRetry (s : TimeoutInput) (w : SigningRefinement.View) :=
  let reserved := timeoutReserved s w
  {retry}

def timeoutFence (t w : SigningRefinement.View) (retry : Bool) :=
  {timeout_fence}

def timeoutAccepted (s : TimeoutInput) (w : SigningRefinement.View) : Bool :=
  let retry := timeoutRetry s w
  {timeout_guard}

def timeoutAdvances (s : TimeoutInput) (w : SigningRefinement.View) : Bool :=
  {advances}

def timeoutCellAt (s : TimeoutInput) (w : SigningRefinement.View) :=
  if timeoutAdvances s w then s.advanced else s.source

def timeoutCarry (s : TimeoutInput) (w : SigningRefinement.View) : Option CommitSelection.Candidate :=
  let reserved := timeoutReserved s w
  let cell := timeoutCellAt s w
  {carry}

def timeoutEvent (w : SigningRefinement.View) (carried : Option CommitSelection.Candidate) : Event :=
  .timeout w.val (carried.map fun q => q.view.val)

/-- The signed load attestation (§6.7). `map_or_else` yields the reserved record's `load` or
`current_load()`. That one value is cloned into the stored `RecordedTimeout.load` before
`persist` and moved into `build_timeout`, so the stored load and the signed load are the same. -/
def timeoutLoad (reservedLoad current : List UInt8) (s : TimeoutInput) (w : SigningRefinement.View) :
    List UInt8 :=
  if (timeoutReserved s w).isSome then reservedLoad else current

def timeoutRun (s : TimeoutInput) (w : SigningRefinement.View) : List CTEffect :=
  let cell := timeoutCellAt s w
  let carried := timeoutCarry s w
  let e := timeoutEvent w carried
  if timeoutAccepted s w then
    (if timeoutAdvances s w then [.advance w] else []) ++ {tmo}
  else []
"""



def _timeout_build_arm(mir, graph, projection, success):
    """Execute one Option::Try branch of the checked constructor with SSA value expressions."""
    slots = {"_3": "w", "_4": "carried", "_5": "load"}
    current = "beforeSign"
    pc, visited = 0, set()
    request = None
    core_names = {i: field for field, i in fields(mir, "Core").items()}
    me_names = {i: field for field, i in fields(mir, "Me").items()}
    core = {"instance": "instanceId", "height": "height"}
    me = {"slot": "slot", "index": "member"}
    inputs = lambda row: [slots[n] for n in re.findall(r"\b(?:copy|move) (_\d+)\b", row)]

    while pc not in visited:
        visited.add(pc)
        rows = graph[pc]
        if pc == 0:
            # as_ref borrows the very Option moved into the returned TimeoutVote.
            borrow = re.fullmatch(r"(_\d+) = &(_\d+);", rows[4])
            _ct_require(borrow, "build_timeout carried borrow")
            ref = re.fullmatch(r"(_\d+) = std::option::Option::<Qc>::as_ref\(move (_\d+)\).*", rows[5])
            _ct_require(ref and ref[2] == borrow[1], "build_timeout as_ref")
            slots[ref[1]] = slots[borrow[2]]
        elif pc == 1:
            dst = re.match(r"(_\d+) = ", rows[0])[1]
            slots[dst] = f"({inputs(rows[0])[0]}.map {projection})"
        elif pc in {2, 8}:
            if pc == 8:
                # Continue yields the signature produced by the preceding call.
                cont = re.fullmatch(r"(_\d+) = copy \(\(_14 as Continue\)\.0: types::Signature\);", rows[0])
                _ct_require(cont, "build_timeout Continue")
                slots[cont[1]] = "signature"
            read = rows[0 if pc == 2 else 1]
            dst, field = re.fullmatch(r"(_\d+) = &?(?:copy )?\(\(\*_1\)\.(\d+): types::Hash32\);", read).groups()
            slots[dst] = current + "." + core[core_names[int(field)]]
            # The remaining instructions load the boxed config and calculate the
            # alignment assertion. Only the assertion's normal edge is considered.
        elif pc == 3:
            dst, field = re.fullmatch(r"(_\d+) = copy \(_2\.(\d+): usize\);", rows[0]).groups()
            slots[dst] = me[me_names[int(field)]]
            kind = re.fullmatch(r"(_\d+) = SigningKind::(Timeout);", rows[1])
            slots[kind[1]] = "." + kind[2].lower()
            height = re.fullmatch(r"(_\d+) = copy \(\(\*_1\)\.(\d+): u64\);", rows[2])
            _ct_require(height and core_names[int(height[2])] == "height", "build_timeout signing height")
            slots[height[1]] = current + ".height"
            borrow = re.fullmatch(r"(_\d+) = &(_\d+);", rows[3])
            deref = re.fullmatch(r"(_\d+) = <std::vec::Vec<u8> as Deref>::deref\(copy (_\d+)\).*", rows[4])
            _ct_require(borrow and deref and deref[2] == borrow[1], "build_timeout preimage borrow")
            slots[deref[1]] = slots[borrow[2]]  # Vec::deref borrows exactly the preimage bytes.
        elif pc == 4:
            # Core::sign receives self, slot, phase, height, view and the byte slice.
            args = re.findall(r"\b(?:copy|move) (_\d+)\b", rows[0])
            request = "⟨" + ", ".join(slots[n] for n in args[1:]) + "⟩"
            current = "afterSign"
        elif pc == 5:
            pass  # Pure Option::Try branch; its tag is consumed below.
        elif pc == 6:
            tag = 0 if success else 1
            targets = dict(re.findall(r"(otherwise|\d+): bb(\d+)", rows[-1]))
            _ct_require(graph[int(targets["otherwise"])] == ["unreachable;"], "build_timeout residual tag")
            pc = int(targets[str(tag)])
            continue
        elif pc == 9:
            slots["_0"] = "none"  # FromResidual<Option<Infallible>>::from_residual(None)
        elif pc in {10, 11, 12, 20, 21}:
            # Drops have no vote result on their normal edges. bb20/21 assert
            # non-nullness before the corresponding epoch load.
            pass
        elif pc == 22:
            epoch = re.fullmatch(r"(_\d+) = &\(\(\*_\d+\)\.1: types::EpochId\);", rows[0])
            height = re.fullmatch(r"(_\d+) = copy \(\(\*_1\)\.(\d+): u64\);", rows[1])
            load = re.fullmatch(r"(_\d+) = &(_\d+);", rows[2])
            _ct_require(epoch and height and core_names[int(height[2])] == "height" and load,
                        "build_timeout preimage inputs")
            slots[epoch[1]] = current + ".epoch"
            slots[height[1]] = current + ".height"
            slots[load[1]] = slots[load[2]]
            call = re.fullmatch(r"(_\d+) = tmo_preimage\((.*)\) -> .*", rows[3])
            _ct_require(call, "build_timeout tmo_preimage")
            slots[call[1]] = "⟨" + ", ".join(inputs(rows[3])) + "⟩"
        elif pc == 23:
            for row in rows:
                if m := re.fullmatch(r"(_\d+) = copy \(\(\*_\d+\)\.1: types::EpochId\);", row):
                    slots[m[1]] = current + ".epoch"
                elif m := re.fullmatch(r"(_\d+) = copy \(\(\*_1\)\.(\d+): u64\);", row):
                    _ct_require(core_names[int(m[2])] == "height", "build_timeout vote height")
                    slots[m[1]] = current + ".height"
                elif m := re.fullmatch(r"(_\d+) = move (_\d+);", row):
                    slots[m[1]] = slots[m[2]]
                elif m := re.fullmatch(r"(_\d+) = copy \(_2\.(\d+): u32\);", row):
                    slots[m[1]] = me[me_names[int(m[2])]]
                elif m := re.fullmatch(r"(_\d+) = TimeoutVote \{ (.*) \};", row):
                    values = {field: slots[n] for field, n in re.findall(r"(\w+): (?:copy|move) (_\d+)", m[2])}
                    _ct_require(set(values) == {"instance", "epoch", "height", "view", "high_pqc", "signer",
                                                "sig", "load"}, "build_timeout vote fields")
                    slots[m[1]] = "⟨" + ", ".join(values[field] for field in
                        ("instance", "epoch", "height", "view", "high_pqc", "signer", "sig", "load")) + "⟩"
                elif m := re.fullmatch(r"_0 = std::option::Option::<TimeoutVote>::Some\(move (_\d+)\);", row):
                    slots["_0"] = "some " + slots[m[1]]
                elif re.fullmatch(r"_\d+ = const false;", row) or row.startswith("drop("):
                    pass
                else:
                    raise Unsupported(f"build_timeout bb23: {row}")
        elif pc == 13:
            _ct_require(request is not None and "_0" in slots, "build_timeout incomplete return")
            return request, slots["_0"]
        else:
            raise Unsupported(f"unclassified normal build_timeout block {pc}")
        edge = re.search(r" -> (?:\[(?:success|return): )?bb(\d+)", rows[-1])
        _ct_require(edge, f"build_timeout bb{pc}: missing normal successor")
        pc = int(edge[1])
    raise Unsupported("build_timeout contains an unmodeled loop")


def generate_build_timeout(mir):
    graphs = _ct_checked(mir)
    graph = graphs["build_timeout"]
    closure = graphs["build_timeout::{closure#0}"][0]
    index = int(re.fullmatch(r"_0 = copy \(\(\*_2\)\.(\d+): u64\);", closure[0])[1])
    _ct_require(index == fields(mir, "Qc")["view"], "build_timeout hq source")
    request, ok = _timeout_build_arm(mir, graph, "qcView", True)
    refused_request, refused = _timeout_build_arm(mir, graph, "qcView", False)
    _ct_require(refused_request == request, "build_timeout branch-dependent signature request")
    return f"""
/-- Opaque identifiers for the Core domain fields read on either side of Core::sign. -/
structure TimeoutBuildContext where
  instanceId : Nat
  epoch : Nat
  height : UInt64
  deriving DecidableEq

/-- Exactly the arguments passed to tmo_preimage. Its byte encoding is external. -/
structure TimeoutPreimageArgs where
  instanceId : Nat
  epoch : Nat
  height : UInt64
  view : SigningRefinement.View
  hq : Option SigningRefinement.View
  /-- The signed load attestation's bytes (`Bitmap`). -/
  load : List UInt8
  deriving DecidableEq

inductive TimeoutBuildKind where | timeout
  deriving DecidableEq

structure TimeoutSignerArgs where
  slot : Nat
  kind : TimeoutBuildKind
  height : UInt64
  view : SigningRefinement.View
  message : TimeoutPreimageArgs
  deriving DecidableEq

/-- The carried certificate is an opaque complete value. Only its view enters the preimage. -/
structure BuiltTimeoutVote (Q : Type) where
  instanceId : Nat
  epoch : Nat
  height : UInt64
  view : SigningRefinement.View
  highPqc : Option Q
  memberIndex : UInt32
  signature : Nat
  load : List UInt8

def buildTimeoutRequest {{Q : Type}} (qcView : Q → SigningRefinement.View)
    (beforeSign : TimeoutBuildContext) (slot : Nat) (w : SigningRefinement.View)
    (carried : Option Q) (load : List UInt8) : TimeoutSignerArgs :=
  {request}

def buildTimeoutNormal {{Q : Type}} (qcView : Q → SigningRefinement.View)
    (beforeSign afterSign : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (w : SigningRefinement.View) (carried : Option Q) (load : List UInt8)
    (sign : TimeoutSignerArgs → Option Nat) : Option (BuiltTimeoutVote Q) :=
  match sign (buildTimeoutRequest qcView beforeSign slot w carried load) with
  | none => {refused}
  | some signature => {ok}
"""


def generate(mir):
    header = """-- Generated by scripts/formal/sumeragi_signing_mir.py.
import Sumeragi.PrepareReservation
import Sumeragi.CommitSelection

namespace Sumeragi.CompiledSigningProgram
"""
    return header + generate_record(mir) + generate_prepare(mir) + ct_generate(mir) + generate_build_timeout(mir) + "\nend Sumeragi.CompiledSigningProgram\n"


def check_signing(mir, expected):
    actual = generate(mir)
    if actual != expected:
        raise Unsupported("compiled signing program changed; regenerate and review")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    modes.add_argument("--writers", action="store_true")
    parser.add_argument("--mir", type=Path, help="read a retained reducer MIR file")
    args = parser.parse_args(argv)
    try:
        mir = args.mir.read_text() if args.mir else reader.compile_mir()
        if args.writers:
            print("\n".join(writers(mir)))
        elif args.check:
            check_signing(mir, OUTPUT.read_text())
            print("Compiled signing program matches the reducer MIR.")
        else:
            program = generate(mir)
            if not OUTPUT.exists() or OUTPUT.read_text() != program:
                OUTPUT.write_text(program)
            print("Generated", OUTPUT.relative_to(ROOT))
    except (Unsupported, OSError) as err:
        parser.exit(1, f"{err}\n")


if __name__ == "__main__":
    main()
