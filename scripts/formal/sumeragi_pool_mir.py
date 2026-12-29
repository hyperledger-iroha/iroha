"""Translate custody-relevant normal returns of the reducer's vote-pool methods.

Each row in CALLER_BLOCKS is a reviewed straight-line MIR instruction sequence.
Control flow, branch operands and comparisons are interpreted separately. The
successor-set check protects the reaching definitions used by a row (notably
the join in on_vote and the reborrow of the iterator in raise_stage). Integer
comparisons and switch destinations are read from the supplied compiler output.
The remaining methods called by these rows are explicit projection boundaries.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
from functools import lru_cache
import re
from pathlib import Path

import sumeragi_reducer_mir as mir_reader
from sumeragi_reducer_mir import Unsupported

OUTPUT = mir_reader.ROOT / "formal/lean/Sumeragi/CompiledPoolProgram.lean"


def insist(value, message):
    if not value:
        raise Unsupported("pool MIR: " + str(message))


@lru_cache(maxsize=1)
def mir_index(mir):
    """Index candidate line starts only. Full bodies always come from the input.

    Every item selector starts with ^fn or ^const. Every aggregate accepted by
    mir_reader.fields starts with eight spaces and a local, and contains ' { '.
    Retaining all candidates preserves duplicate-name and layout checks.
    """
    headers = tuple(hit.start() for hit in re.finditer(r"^(?:fn |const )", mir, re.M))
    aggregates = "\n".join(line for line in mir.split("\n")
                           if line.startswith("        _") and " { " in line)
    return headers, aggregates


def header_matches(mir, pattern):
    regex = re.compile(pattern, re.M)
    return [hit for offset in mir_index(mir)[0] if (hit := regex.match(mir, offset))]


def fields(mir, name):
    return mir_reader.fields(mir_index(mir)[1], name)


def caller_item(mir, name, signature, kind="fn"):
    owner = r"votes::<impl at crates/iroha_sumeragi/src/machine/votes\.rs:\d+:\d+: \d+:\d+>"
    pattern = rf"^{kind} {owner}::{re.escape(name)}{signature} \{{$"
    matches = header_matches(mir, pattern)
    insist(len(matches) == 1, name + " owner, name or signature")
    end = mir.find("\n}", matches[0].end())
    insist(end >= 0, name + " body")
    return mir[matches[0].start():end + 2]


def caller_blocks(item):
    """Retain all normal and unwind blocks; reject text between blocks."""
    blocks = {}
    lines = item.splitlines()[1:-1]
    first = next((i for i, s in enumerate(lines) if s.startswith("    bb")), -1)
    insist(first >= 0, "missing entry block")
    # MIR's preamble is lexical scopes, debug info, register declarations and
    # closure capture types; executable statements must live in a basic block.
    for s in lines[:first]:
        insist(not s or re.fullmatch(r"\s+(?:let (?:mut )?_\d+: .+;|debug .+ => .+;|scope \d+ \{|\})", s),
               f"unexpected declaration {s}")
    j = first
    while j < len(lines):
        if not lines[j]:
            j += 1
            continue
        header = re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", lines[j])
        insist(header, lines[j])
        n = int(header[1])
        insist(n not in blocks, "duplicate block")
        body = []
        j += 1
        while j < len(lines) and lines[j] != "    }":
            insist(re.fullmatch(r"        \S.*;", lines[j]), lines[j])
            body.append(lines[j].strip())
            j += 1
        insist(body and j < len(lines), "missing block end")
        blocks[n] = (bool(header[2]), body)
        j += 1
    return blocks


SIGNATURES = {
    "on_vote": r"\(_1: &mut Core, _2: Vote\) -> \(\)",
    "pool_insert": r"\(_1: &mut Core, _2: &Vote\) -> \(\)",
    "try_form_qc": r"\(_1: &mut Core, _2: &Vote\) -> \(\)",
    "raise_stage": r"\(_1: &mut Core, _2: u8\) -> \(\)",
}
for _name, _arg in [("on_vote::{closure#0}", "Qc"), ("on_vote::{closure#1}", "Vote"),
                    ("try_form_qc::{closure#0}", "Qc"), ("raise_stage::{closure#0}", "Vote")]:
    SIGNATURES[_name] = (r"\(_1: \{closure@crates/iroha_sumeragi/src/machine/votes\.rs:"
                         rf"\d+:\d+: \d+:\d+\}}, _2: &{_arg}\) -> bool")
for _name in ("on_vote", "try_form_qc"):
    SIGNATURES[_name + "::promoted[0]"] = ": &VoteKind ="


@dataclass(frozen=True)
class Block:
    successors: tuple[int, ...]
    comparison: str | None


REL = {"Le": "≤", "Ge": "≥", "Lt": "<", "Gt": ">", "Eq": "=", "Ne": "≠"}


def decode_row(raw):
    cleanup, body = raw
    statements = " ".join(body)
    branches = tuple(int(s) for s in re.findall(r"\bbb(\d+)\b", body[-1]))
    # In a two-way Boolean switch the data flow before either successor is
    # identical. A swapped destination is translated with its actual polarity.
    shape = statements
    if body[-1].startswith("switchInt("):
        shape = re.sub(r"\bbb\d+\b", "bb?", shape)
    comparison = re.findall(r"\b(Le|Ge|Lt|Gt|Eq|Ne)\(", shape)
    insist(len(comparison) <= 1, statements)
    return cleanup, re.sub(r"\b(?:Le|Ge|Lt|Gt|Eq|Ne)\(", "cmp(", shape), branches, next(iter(comparison), None)


def decode_caller(mir, method):
    if method in ("on_vote", "pool_insert", "raise_stage"):
        mir_reader.check_vote_clone(mir)
    body = caller_item(mir, method, SIGNATURES[method], "const" if "promoted" in method else "fn")
    graph = caller_blocks(body)
    rows = CALLER_BLOCKS[method]
    insist(set(rows) == set(graph), method + " missing or extra block")
    decoded = {}
    for i, raw in graph.items():
        cleanup, shape, edges, cmp = decode_row(raw)
        want_cleanup, instructions = rows[i]
        _, expected, original, expected_cmp = decode_row((want_cleanup, instructions.splitlines()))
        # Track projected Boolean branches by destination. Discriminant/drop
        # and frame-only branches have fixed meanings in their idioms.
        valid_edges = (sorted(edges) == sorted(original) if i in BOOLEAN_SWITCHES.get(method, ())
                       else edges == original)
        insist(cleanup == want_cleanup and shape == expected and valid_edges,
               f"{method} bb{i}: {shape}")
        # The effect of non-corresponding closure predicates is observable in
        # the parent. Interpret the comparisons used by the observation below;
        # lock the other comparison idioms (including closure bodies) exactly.
        changed = (method, i) in VARIABLE_COMPARISONS
        insist(changed or cmp == expected_cmp, f"{method} bb{i}: {cmp}")
        decoded[i] = Block(edges, cmp)
    return decoded


BOOLEAN_SWITCHES = {
    "on_vote": {1, 5, 6, 9, 34, 38},
    "pool_insert": {2, 6, 7, 11, 14, 17},
    "try_form_qc": {1, 4, 8},
    "raise_stage": {0, 1, 25},
}


VARIABLE_COMPARISONS = {
    ("on_vote", 1), ("on_vote", 4), ("on_vote", 5), ("on_vote", 9),
    ("try_form_qc", 8), ("try_form_qc::{closure#0}", 0),
    ("pool_insert", 6), ("pool_insert", 7), ("pool_insert", 14),
    ("raise_stage", 0),
}


def condition(test, yes, no):
    # Hash-free syntactic simplifications of a Boolean decision tree.
    if yes == no:
        return yes
    if test == "true":
        return yes
    if test == "false":
        return no
    if yes == "true" and no == "false":
        return test
    if no == "false" and isinstance(yes, str):
        return f"({test} && {yes})"
    if yes == "false" and isinstance(no, str):
        return f"(!{test} && {no})"
    if isinstance(yes, tuple) and yes[2] == no:
        return condition(f"({test} && {yes[0]})", yes[1], no)
    if isinstance(no, tuple) and no[1] == yes:
        return condition(f"({test} || {no[0]})", yes, no[2])
    return (test, yes, no)


def render_tree(tree, depth=2):
    if not isinstance(tree, tuple):
        return tree
    pred, yes, no = tree
    pad = " " * depth
    return f"if {pred} then\n{pad}  {render_tree(yes, depth+2)}\n{pad}else\n{pad}  {render_tree(no, depth+2)}"


def compare(op, left, right):
    insist(op in REL, f"comparison {op}")
    return f"(decide ({left} {REL[op]} {right}))"


def run_caller(method, graphs):
    """Execute the checked block idioms over the selected symbolic state.

    Guards that affect only proxy replies, retry-slot writes or error reports
    still fork; both continuations must have the same projected observation
    before the fork may disappear. The array iterator is exactly two slots.
    Cleanup blocks are checked but never yield a normal-return observation.
    """
    graph = graphs[method]

    def visit(i, state, depth=0):
        insist(depth <= 180, f"unexpected cycle in {method}")
        b = graph[i]
        # In call/drop blocks the first edge is normal, the second is unwind.
        def goto(j, **changes):
            return visit(j, {**state, **changes}, depth + 1)
        def advance(**changes):
            return goto(b.successors[0], **changes)
        def boolean(test):
            # All Boolean MIR switches here have [0: ..., otherwise: ...].
            return condition(test, goto(b.successors[1]), goto(b.successors[0]))
        def options(condition_name, tag_one_first=True):
            yes, no, impossible = b.successors
            insist(graph[impossible].successors == () and impossible in {13, 14, 58},
                   f"variant dispatch {method} bb{i}")
            return condition(condition_name, goto(yes if tag_one_first else no),
                             goto(no if tag_one_first else yes))
        def rel(left, right):
            return compare(b.comparison, left, right)

        if method == "on_vote":
            # The reply subgraph may mark an (unanswered) signer and send its
            # cached QC. Its callees frame signer slots and vote eligibility.
            if i == 1:
                return boolean(rel("x.fields.view.toNat", "(min (2^64-1) (s.view.toNat+1))"))
            if i == 3:
                return advance(window="false")
            if i == 4:
                return advance(window=rel("(min (2^64-1) (x.fields.view.toNat+1))", "s.view.toNat"))
            if i == 5:
                return boolean(rel("x.fields.height", "s.height"))
            if i == 6:
                return boolean(state["window"])
            if i == 9:
                return boolean(rel("x.signer", "n"))
            if i in {11, 15, 18, 23}:
                return boolean(f"replyGuard{i}")
            if i in {21, 25}:
                return options(f"replyVariant{i}")
            if i == 34:
                return boolean("(slot.any (fun old => poolSameValue old x))")
            if i == 38:
                return boolean("(!(verify x))")
            if i == 39:
                return options("slot.isSome")
            if i == 40:
                return advance(admitted="true")
            # An unsuccessful or conflicting vote can only drop the displaced
            # value and input. Both drop-flag outcomes must agree.
            if i in (44, 47):
                return boolean(f"replyGuard{i}")
            if i == 49:
                return options("replyVariant49")
            if i == 45:
                return state["admitted"]
        elif method == "try_form_qc":
            if i == 1:
                return boolean("(x.fields.kind == .prepare)")
            if i == 4:
                op = graphs["try_form_qc::{closure#0}"][0].comparison
                return boolean("(high.any (fun w => " + compare(op, "w", "x.fields.view") + "))")
            if i == 8:
                return boolean(rel("votes.length", "q"))
            if i == 9:
                return advance(votes="(votes.take q)")
            if i == 12:
                return advance(result=f"(form n {state['votes']})")
            if i == 13:
                # Result discriminants 0=Ok, 1=Err; only the Ok route can
                # consume this exact QC. Collapse the normalized Option bind.
                ok, err, impossible = b.successors
                insist(impossible == 14, "form_qc Result discriminant")
                yes, no = goto(ok), goto(err)
                if yes == state["result"] and no == "none":
                    return yes
                return condition(f"{state['result']}.isSome", yes, no)
            if i == 15:
                return condition("aggregationFailed", goto(b.successors[0]), goto(b.successors[1]))
            if i in {16, 21}:
                return options("qcPrepare", True)
            if i in {22, 23}:
                return advance(certificate=state["result"])
            if i == 27:
                return state["certificate"]
        elif method == "pool_insert":
            pool, site = state["pool"], state["site"]
            if i == 2:
                return boolean("((poolGet p x.fields.kind x.fields.view x.signer).isSome)")
            if i == 4:
                return advance(pool="added")
            if i == 6:
                return boolean(rel("x.fields.view", f"{site}.view"))
            if i == 7:
                return boolean(rel(f"{site}.stage", "2"))
            if i == 11:
                return boolean(f"({site}.mine != some {site}.proxy)")
            if i == 14:
                return boolean(rel(f"(poolSignersInView n {pool} {site}.view {site}.mine)", "((n-1)/3)"))
            if i == 15:
                return advance(pool="raised.1", site="raised.2")
            if i == 17:
                return boolean(f"(sameHeight {site} s.height)")
            if i == 18:
                return advance(certificate=f"tryForm form n {pool} {site}.high x")
            if i == 19:
                return f"({pool}, {state['certificate']})"
        elif method == "raise_stage":
            if i == 0:
                return boolean(rel("target", "s.stage"))
            if i == 1:
                return boolean("s.awaiting")
            if i == 2:
                return advance(site="bumped")
            if i == 11:
                k = state["slot"]
                insist(k <= 2, "array iterator revisited after exhaustion")
                return advance(slot=k+1, present="true" if k < 2 else "false")
            if i == 12:
                yes, no, impossible = b.successors
                insist(impossible == 13, "iterator discriminant")
                return goto(no if state["present"] == "true" else yes)
            if i in {14, 19}:
                return options(f"retxGuard{i}")
            if i == 23:
                return advance(site="prepared.2", pool="prepared.1")
            if i == 25:
                return boolean("(sameHeight prepared.2 bumped.height)")
            if i == 26:
                return advance(pool="committed.1", site="committed.2")
            if i == 28:
                return f"({state['pool']}, {state['site']})"
        insist(b.successors, f"unexpected normal return {method} bb{i}")
        return advance()

    result = render_tree(visit(0, dict(pool="p", site="s", admitted="false",
                                      certificate="none", votes="votes", slot=0)))
    insist(not re.search(r"replyGuard|replyVariant|retxGuard|aggregationFailed|qcPrepare", result),
           "unmodelled branch affects the observation in " + method)
    return result


def callers_program(mir):
    # All the numeric projections in the idioms must still select the named
    # fields, even if a change elsewhere reorders fields with the same type.
    layouts = {
        "Core": {"crypto": 1, "local": 2, "instance": 3, "halted": 11, "now": 12, "out": 13,
                 "awaiting": 19, "height": 20, "view": 21, "cfg": 22, "rnd": 24,
                 "me": 31, "stage": 35, "mine": 40, "retx": 41, "answered": 53,
                 "votes": 54, "high_pqc": 56, "reported": 60, "pm": 65},
        "Me": {"index": 1, "signs": 2},
        "Committee": {"members": 0},
        "Round": {"order": 0, "q": 1},
        "Vote": {"kind": 0, "height": 3, "view": 4, "signer": 7},
        "Qc": {"kind": 0, "view": 4},
        "HeightConfig": {"epoch": 0, "committee": 1},
        "Mine": {"prepare": 1, "commit": 2},
        "LocalParams": {"rebroadcast_interval": 4},
        "Retx": {"next": 0, "k": 1},
    }
    for name, projections in layouts.items():
        actual = fields(mir, name)
        insist(projections.items() <= actual.items(), f"unexpected named {name} projections")
    graphs = {name: decode_caller(mir, name) for name in SIGNATURES}
    return f"""

/-- Whether normal execution calls pool_insert on this received vote. -/
def admits (verify : Vote → Bool) (s : ReceiveVote.Core) (n : Nat) (x : Vote) : Bool :=
  let slot := poolGet s.votes x.fields.kind x.fields.view x.signer
  {run_caller('on_vote', graphs)}

/-- Certificate supplied to the outer on_qc or commit_height call. -/
def tryForm (form : Nat → List Vote → Option QC) (n : Nat) (p : Pool) (high : Option UInt64)
    (x : Vote) : Option QC :=
  let votes := poolMatching n p x
  let q := quorum n
  {run_caller('try_form_qc', graphs)}

/-- Pool and certificate at the outer formation site, before certificate consumption. -/
def insert (form : Nat → List Vote → Option QC) (n : Nat) (raise : ReceivedQuorum.Raise)
    (s : Site) (p : Pool) (x : Vote) : Pool × Option QC :=
  let added := poolPut n p x
  let raised := raise added s
  {run_caller('pool_insert', graphs)}

/-- Pool/site projection of stage escalation. Routing and retry-slot updates frame these
fields. Both reentrant signing calls return their actual projected poststates. -/
def raiseStage (prepare commit : ReceivedQuorum.Raise) (target : UInt8)
    (p : Pool) (s : Site) : Pool × Site :=
  let bumped := {{s with stage := target}}
  let prepared := prepare p bumped
  let committed := commit prepared.1 prepared.2
  {run_caller('raise_stage', graphs)}
"""


# The custody projection of route/send/broadcast/report covers their whole
# bodies including drops and overflow assertions on normal returns. Their only
# mutable Core borrows lead to output actions and evidence deduplication.
# The named call boundary for pure Core readers is a shared Rust borrow.
_FRAME_LEAVES = {
    'coreVerifier': ('machine/mod', 'verifier', "(_1: &Core, _2: &HeightConfig) -> Verifier<'_>"),
    'verifierNew': ('crypto', 'new', "(_1: &dyn crypto::Crypto, _2: &Hash32, _3: &EpochId, _4: &Committee) -> Verifier<'_>"),
    'epochFields': ('types', 'fmt', "(_1: &EpochConfig, _2: &mut Formatter<'_>) -> std::result::Result<(), std::fmt::Error>"),
    'epochFieldNames': ('types', 'fmt::promoted[0]', ': &[&str; 6] ='),
    'myIndex': ('machine/mod', 'my_index', '(_1: &Core) -> std::option::Option<u32>'),
    'myIndexField': ('machine/mod', 'my_index::{closure#0}', '(_1: {closure@crates/iroha_sumeragi/src/machine/mod.rs:753:21: 753:25}, _2: Me) -> u32'),
    'proxyTail': ('topology', 'proxy_tail', '(_1: &Round) -> u32'),
    "route": ("machine/votes", "route", "(_1: &mut Core, _2: &Vote) -> ()"),
    "send": ("machine/mod", "send", "(_1: &mut Core, _2: types::PublicKey, _3: WireMessage) -> ()"),
    "broadcast": ("machine/mod", "broadcast", "(_1: &mut Core, _2: std::vec::Vec<types::PublicKey>, _3: WireMessage) -> ()"),
    "report": ("machine/mod", "report", "(_1: &mut Core, _2: EvKey, _3: Evidence) -> ()"),
    "sameHeight": ("machine/mod", "same_height", "(_1: &Core, _2: u64) -> bool"),
    "signer": ("machine/mod", "signer", "(_1: &Core) -> std::option::Option<Me>"),
    "signs": ("machine/mod", "signer::{closure#0}", "(_1: {closure@crates/iroha_sumeragi/src/machine/mod.rs:749:24: 749:28}, _2: &Me) -> bool"),
    "coreSize": ("machine/mod", "n", "(_1: &Core) -> usize"),
    "committeeSize": ("types", "n", "(_1: &Committee) -> usize"),
    "faultCount": ("types", "f", "(_1: &Committee) -> usize"),
    "quorumSize": ("types", "q", "(_1: &Committee) -> usize"),
}


def leaf_header(mir, path, method, signature):
    owner = re.escape(f"crates/iroha_sumeragi/src/{path}.rs")
    pattern = (r"^fn [\w:]*<impl at " + owner + r":\d+:\d+: \d+:\d+>::"
               + re.escape(method + signature) + r" \{$")
    matches = header_matches(mir, pattern)
    insist(len(matches) == 1, f"expected one {path}::{method}{signature}")
    return matches[0]


def leaf_body(mir, path, method, signature):
    if method == "fmt::promoted[0]":
        # EpochConfig has no named aggregate constructor in this library MIR.
        # rustc's derived Debug emits adjacent name and value arrays. Resolve
        # the promoted names by the exact owner of the typed fmt declaration.
        fmt = leaf_header(mir, *_FRAME_LEAVES["epochFields"])
        owner = fmt[0].removeprefix("fn ").split("::fmt(", 1)[0]
        hits = header_matches(mir, r"^const " + re.escape(owner + "::" + method + signature) + r" \{$")
        insist(len(hits) == 1, "missing or ambiguous epoch field names")
        hit = hits[0]
    else:
        hit = leaf_header(mir, path, method, signature)
    end = mir.find("\n}", hit.end())
    insist(end >= 0, f"unterminated {method}")
    return caller_blocks(mir[hit.start():end + 2])


def project_frames(mir):
    """Check fixed instruction idioms for helpers used by the projected caller.

    route forwards a mutable Core to send/broadcast, which mutate only out.
    report mutates reported and out. All remaining Core arguments are shared.
    Scope, locals and Rust library calls are checked before projecting away
    these effects. same_height returns (height == before && !awaiting && !halted).
    signer is Option::filter on me with signs && !awaiting; a missing me
    remains None in any stage. The verifier constructor selects Core.crypto,
    Core.instance and the current HeightConfig's epoch.id and committee. The
    local index is me.map(index). On a normal return the current proxy is
    Round.order[Round.q-1]; construction of the round ordering is external.
    Committee size, fault threshold and quorum come from the arithmetic proof.
    """
    mir_reader.check_vote_clone(mir)
    for name, (path, method, signature) in _FRAME_LEAVES.items():
        graph = leaf_body(mir, path, method, signature)
        expected = _FRAME_ROWS[name]
        insist(set(expected) == set(graph), f"{name} unexpected frame block")
        for bb, (cleanup, code) in graph.items():
            want_cleanup, want = expected[bb]
            insist(cleanup == want_cleanup and code == want.splitlines(), f"{name} bb{bb} frame projection")


def observer_body(mir, name, path):
    """Evaluate every block on the abstract domain unreachable | observer.

    Dead code has no normal states in this specialization. Still decode its
    instruction/terminator vocabulary and verify every successor. A previously
    dead signing operation reached on the observer edge fails closed.
    """
    graph = leaf_body(mir, path, name, "(_1: &mut Core) -> ()")
    expected, vocabulary = _OBSERVER_OPS[name]
    insist(set(graph) == set(range(expected)), f"{name} unexpected observer blocks")
    cleanups = {"try_prepare": {43, 50, 51, 52}, "try_commit": set()}[name]
    for bb, (cleanup, code) in graph.items():
        insist(cleanup == (bb in cleanups), f"{name} bb{bb} cleanup label")
        for position, opcode in enumerate(code):
            # Erase only destination numbers here. Actual edges are read below.
            shape = re.sub(r"\bbb\d+\b", "bb?", opcode)
            insist(shape in vocabulary, f"{name} bb{bb} unknown observer opcode: {opcode}")
            terminator = (" -> " in opcode or opcode in {"resume;", "return;", "unreachable;"})
            insist(terminator == (position + 1 == len(code)), f"{name} bb{bb} misplaced terminator")
            for target in re.findall(r"\bbb(\d+)\b", opcode):
                insist(int(target) in graph, f"{name} bb{bb} missing destination {target}")

    values = {"_1": "core"}
    path_taken = set()
    bb = 0
    while bb not in path_taken:
        path_taken.add(bb)
        cleanup, code = graph[bb]
        insist(not cleanup, f"{name} observer fell into unwinding")
        for pos, op in enumerate(code):
            if match := re.fullmatch(r"(_\d+) = &\(\*(_\d+)\);", op):
                insist(values.get(match[2]) == "core", op)
                values[match[1]] = "core"
            elif match := re.fullmatch(r"(_\d+) = Core::signer\(move (_\d+)\) -> \[return: bb(\d+), unwind continue\];", op):
                insist(values.get(match[2]) == "core" and pos + 1 == len(code), op)
                values[match[1]] = "none"
                bb = int(match[3])
                break
            elif match := re.fullmatch(r"(_\d+) = discriminant\((_\d+)\);", op):
                insist(values.get(match[2]) == "none", op)
                values[match[1]] = "zero"
            elif match := re.fullmatch(r"switchInt\(move (_\d+)\) -> \[1: bb\d+, 0: bb(\d+), otherwise: bb\d+\];", op):
                insist(values.get(match[1]) == "zero" and pos + 1 == len(code), op)
                bb = int(match[2])
                break
            elif op == "return;" and pos + 1 == len(code):
                return "(p, s)"
            else:
                raise Unsupported(f"{name} observer reaches unsupported effect: {op}")
        else:
            raise Unsupported(f"{name} observer block falls through")
    raise Unsupported(f"{name} observer loop")


def observer_program(mir):
    project_frames(mir)
    return "\n\n".join(
        f"/-- No local signing identity. The normal {method} call returns at its signer guard. -/\n"
        f"def {lean} (p : Pool) (s : Site) : Pool × Site := " + observer_body(mir, method, path)
        for method, path, lean in [("try_prepare", "machine/proposal", "observerPrepare"),
                                   ("try_commit", "machine/votes", "observerCommit")]
    )


_FRAME_ROWS = {
    'coreVerifier': {
        0: (False, """_7 = no_retag copy ((*_1).1: std::boxed::Box<dyn crypto::Crypto>);
_9 = copy (_7.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute);
_3 = &(*_9);
_4 = &((*_1).3: types::Hash32);
_8 = no_retag copy ((*_2).0: std::boxed::Box<types::EpochConfig>);
_10 = copy (_8.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute);
_11 = copy _10 as *const () (PtrToPtr);
_12 = copy _11 as usize (Transmute);
_13 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize);
_14 = BitAnd(copy _12, copy _13);
_15 = Eq(copy _14, const 0_usize);
assert(copy _15, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _12) -> [success: bb2, unwind unreachable];"""),
        1: (False, """return;"""),
        2: (False, """_16 = copy _10 as *const () (PtrToPtr);
_17 = copy _16 as usize (Transmute);
_18 = Eq(copy _17, const 0_usize);
_19 = BitAnd(copy _18, const true);
_20 = Not(copy _19);
assert(copy _20, "null reference produced") -> [success: bb3, unwind unreachable];"""),
        3: (False, """_5 = &((*_10).1: types::EpochId);
_6 = &((*_2).1: types::Committee);
_0 = Verifier::<'_>::new(copy _3, copy _4, copy _5, copy _6) -> [return: bb1, unwind continue];"""),
    },
    'verifierNew': {
        0: (False, """_0 = Verifier::<'_> { crypto: copy _1, instance: copy _2, epoch: copy _3, committee: copy _4 };
return;"""),
    },
    'epochFields': {
        0: (False, """_3 = const <types::EpochConfig as std::fmt::Debug>::fmt::promoted[0];
_8 = &((*_1).0: availability::DataAvailabilityLayout);
_7 = copy _8 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_10 = &((*_1).1: types::EpochId);
_9 = copy _10 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_12 = &((*_1).2: types::Hash32);
_11 = copy _12 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_14 = &((*_1).3: u64);
_13 = copy _14 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_16 = &((*_1).4: u64);
_15 = copy _16 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_19 = &((*_1).5: types::Hash32);
_18 = &_19;
_17 = copy _18 as &dyn std::fmt::Debug (PointerCoercion(Unsize, Implicit));
_6 = [move _7, move _9, move _11, move _13, move _15, move _17];
_5 = &_6;
_4 = copy _5 as &[&dyn std::fmt::Debug] (PointerCoercion(Unsize, Implicit));
_20 = const "EpochConfig";
_21 = copy _3 as &[&str] (PointerCoercion(Unsize, Implicit));
_0 = Formatter::<'_>::debug_struct_fields_finish(copy _2, move _20, move _21, copy _4) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'epochFieldNames': {
        0: (False, """_3 = const "id";
_2 = &(*_3);
_5 = const "authority_generation";
_4 = &(*_5);
_7 = const "first_height";
_6 = &(*_7);
_9 = const "last_height";
_8 = &(*_9);
_11 = const "leader_seed";
_10 = &(*_11);
_1 = [const "da_layout", move _2, move _4, move _6, move _8, move _10];
_0 = &_1;
return;"""),
    },
    'myIndex': {
        0: (False, """_2 = copy ((*_1).31: std::option::Option<machine::Me>);
_0 = std::option::Option::<Me>::map::<u32, {closure@crates/iroha_sumeragi/src/machine/mod.rs:753:21: 753:25}>(move _2, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/mod.rs:753:21: 753:25}) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'myIndexField': {
        0: (False, """_0 = copy (_2.1: u32);
return;"""),
    },
    'proxyTail': {
        0: (False, """_3 = &((*_1).0: std::vec::Vec<u32>);
_5 = copy ((*_1).1: usize);
_6 = SubWithOverflow(copy _5, const 1_usize);
assert(!move (_6.1: bool), "attempt to compute `{} - {}`, which would overflow", move _5, const 1_usize) -> [success: bb1, unwind continue];"""),
        1: (False, """_4 = move (_6.0: usize);
_2 = <std::vec::Vec<u32> as Index<usize>>::index(move _3, move _4) -> [return: bb2, unwind continue];"""),
        2: (False, """_0 = copy (*_2);
return;"""),
    },
    'route': {
        0: (False, """_28 = const false;
_27 = const false;
_4 = copy ((*_1).35: u8);
_3 = Ge(move _4, const 2_u8);
switchInt(move _3) -> [0: bb5, otherwise: bb1];"""),
        1: (False, """_6 = &(*_1);
_5 = Core::members_except_me(move _6) -> [return: bb2, unwind continue];"""),
        2: (False, """_28 = const true;
_8 = move _5;
_10 = <Vote as Clone>::clone(copy _2) -> [return: bb3, unwind: bb19];"""),
        3: (False, """_9 = WireMessage::Vote(move _10);
_28 = const false;
_7 = Core::broadcast(copy _1, move _8, move _9) -> [return: bb4, unwind: bb19];"""),
        4: (False, """_28 = const false;
goto -> bb14;"""),
        5: (False, """_12 = &((*_1).24: topology::Round);
_11 = Round::proxy_tail(move _12) -> [return: bb6, unwind continue];"""),
        6: (False, """_15 = std::option::Option::<u32>::Some(copy _11);
_14 = &_15;
_18 = &(*_1);
_17 = Core::my_index(move _18) -> [return: bb7, unwind continue];"""),
        7: (False, """_16 = &_17;
_13 = <std::option::Option<u32> as PartialEq>::ne(move _14, move _16) -> [return: bb8, unwind continue];"""),
        8: (False, """switchInt(move _13) -> [0: bb14, otherwise: bb9];"""),
        9: (False, """_20 = &(*_1);
_19 = Core::member_key(move _20, copy _11) -> [return: bb10, unwind continue];"""),
        10: (False, """_21 = discriminant(_19);
switchInt(move _21) -> [1: bb11, 0: bb14, otherwise: bb20];"""),
        11: (False, """_22 = move ((_19 as Some).0: types::PublicKey);
_27 = const true;
_24 = move _22;
_26 = <Vote as Clone>::clone(copy _2) -> [return: bb12, unwind: bb17];"""),
        12: (False, """_25 = WireMessage::Vote(move _26);
_27 = const false;
_23 = Core::send(copy _1, move _24, move _25) -> [return: bb13, unwind: bb17];"""),
        13: (False, """_27 = const false;
goto -> bb14;"""),
        14: (False, """return;"""),
        15: (True, """resume;"""),
        16: (True, """drop(_24) -> [return: bb15, unwind terminate(cleanup)];"""),
        17: (True, """switchInt(copy _27) -> [0: bb15, otherwise: bb16];"""),
        18: (True, """drop(_8) -> [return: bb15, unwind terminate(cleanup)];"""),
        19: (True, """switchInt(copy _28) -> [0: bb15, otherwise: bb18];"""),
        20: (False, """unreachable;"""),
    },
    'send': {
        0: (False, """_13 = const false;
_12 = const false;
_13 = const true;
_12 = const true;
_5 = &(*_1);
_6 = &_2;
_4 = Core::is_local_key(move _5, copy _6) -> [return: bb1, unwind: bb11];"""),
        1: (False, """switchInt(move _4) -> [0: bb2, otherwise: bb3];"""),
        2: (False, """_8 = &mut ((*_1).13: std::vec::Vec<api::Action>);
_13 = const false;
_10 = move _2;
_12 = const false;
_11 = move _3;
_9 = Action::Send { to: move _10, msg: move _11 };
_7 = std::vec::Vec::<Action>::push(move _8, move _9) -> [return: bb13, unwind: bb11];"""),
        3: (False, """switchInt(copy _12) -> [0: bb4, otherwise: bb8];"""),
        4: (False, """switchInt(copy _13) -> [0: bb5, otherwise: bb9];"""),
        5: (False, """return;"""),
        6: (True, """switchInt(copy _13) -> [0: bb7, otherwise: bb12];"""),
        7: (True, """resume;"""),
        8: (False, """drop(_3) -> [return: bb4, unwind: bb6];"""),
        9: (False, """drop(_2) -> [return: bb5, unwind continue];"""),
        10: (True, """drop(_3) -> [return: bb6, unwind terminate(cleanup)];"""),
        11: (True, """switchInt(copy _12) -> [0: bb6, otherwise: bb10];"""),
        12: (True, """drop(_2) -> [return: bb7, unwind terminate(cleanup)];"""),
        13: (False, """goto -> bb3;"""),
    },
    'broadcast': {
        0: (False, """_12 = const false;
_11 = const false;
_12 = const true;
_11 = const true;
_5 = &_2;
_4 = std::vec::Vec::<types::PublicKey>::is_empty(move _5) -> [return: bb1, unwind: bb11];"""),
        1: (False, """switchInt(move _4) -> [0: bb2, otherwise: bb3];"""),
        2: (False, """_7 = &mut ((*_1).13: std::vec::Vec<api::Action>);
_12 = const false;
_9 = move _2;
_11 = const false;
_10 = move _3;
_8 = Action::Broadcast { to: move _9, msg: move _10 };
_6 = std::vec::Vec::<Action>::push(move _7, move _8) -> [return: bb13, unwind: bb11];"""),
        3: (False, """switchInt(copy _11) -> [0: bb4, otherwise: bb8];"""),
        4: (False, """switchInt(copy _12) -> [0: bb5, otherwise: bb9];"""),
        5: (False, """return;"""),
        6: (True, """switchInt(copy _12) -> [0: bb7, otherwise: bb12];"""),
        7: (True, """resume;"""),
        8: (False, """drop(_3) -> [return: bb4, unwind: bb6];"""),
        9: (False, """drop(_2) -> [return: bb5, unwind continue];"""),
        10: (True, """drop(_3) -> [return: bb6, unwind terminate(cleanup)];"""),
        11: (True, """switchInt(copy _11) -> [0: bb6, otherwise: bb10];"""),
        12: (True, """drop(_2) -> [return: bb7, unwind terminate(cleanup)];"""),
        13: (False, """goto -> bb3;"""),
    },
    'report': {
        0: (False, """_32 = const false;
_32 = const true;
_8 = &(*_1);
_7 = Core::n(move _8) -> [return: bb1, unwind: bb19];"""),
        1: (False, """_9 = MulWithOverflow(const 3_usize, copy _7);
assert(!move (_9.1: bool), "attempt to compute `{} * {}`, which would overflow", const 3_usize, move _7) -> [success: bb2, unwind: bb19];"""),
        2: (False, """_6 = move (_9.0: usize);
_10 = AddWithOverflow(copy _6, const 1_usize);
assert(!move (_10.1: bool), "attempt to compute `{} + {}`, which would overflow", move _6, const 1_usize) -> [success: bb3, unwind: bb19];"""),
        3: (False, """_5 = move (_10.0: usize);
_11 = MulWithOverflow(const 3_usize, copy _5);
assert(!move (_11.1: bool), "attempt to compute `{} * {}`, which would overflow", const 3_usize, move _5) -> [success: bb4, unwind: bb19];"""),
        4: (False, """_4 = move (_11.0: usize);
_13 = &(*_1);
_12 = Core::evidence_signer(move _13, copy _2) -> [return: bb5, unwind: bb19];"""),
        5: (False, """_17 = &((*_1).60: std::collections::BTreeSet<machine::EvKey>);
_16 = BTreeSet::<EvKey>::iter(move _17) -> [return: bb6, unwind: bb19];"""),
        6: (False, """_19 = &(*_1);
_20 = &_12;
_18 = {closure@crates/iroha_sumeragi/src/machine/mod.rs:876:21: 876:24} { self: move _19, signer: move _20 };
_15 = <std::collections::btree_set::Iter<'_, EvKey> as Iterator>::filter::<{closure@crates/iroha_sumeragi/src/machine/mod.rs:876:21: 876:24}>(move _16, move _18) -> [return: bb7, unwind: bb19];"""),
        7: (False, """_14 = <Filter<std::collections::btree_set::Iter<'_, EvKey>, {closure@crates/iroha_sumeragi/src/machine/mod.rs:876:21: 876:24}> as Iterator>::count(move _15) -> [return: bb8, unwind: bb19];"""),
        8: (False, """_23 = &((*_1).60: std::collections::BTreeSet<machine::EvKey>);
_22 = BTreeSet::<EvKey>::len(move _23) -> [return: bb9, unwind: bb19];"""),
        9: (False, """_21 = Ge(move _22, copy _4);
switchInt(move _21) -> [0: bb10, otherwise: bb14];"""),
        10: (False, """_24 = Ge(copy _14, const machine::EVIDENCE_PER_SIGNER);
switchInt(move _24) -> [0: bb11, otherwise: bb14];"""),
        11: (False, """_26 = &mut ((*_1).60: std::collections::BTreeSet<machine::EvKey>);
_25 = BTreeSet::<EvKey>::insert(move _26, copy _2) -> [return: bb12, unwind: bb19];"""),
        12: (False, """switchInt(move _25) -> [0: bb14, otherwise: bb13];"""),
        13: (False, """_28 = &mut ((*_1).13: std::vec::Vec<api::Action>);
_32 = const false;
_31 = move _3;
_30 = Box::<Evidence>::new(move _31) -> [return: bb15, unwind: bb19];"""),
        14: (False, """drop(_3) -> [return: bb16, unwind continue];"""),
        15: (False, """_29 = Action::ReportEvidence(move _30);
_27 = std::vec::Vec::<Action>::push(move _28, move _29) -> [return: bb20, unwind: bb19];"""),
        16: (False, """return;"""),
        17: (True, """resume;"""),
        18: (True, """drop(_3) -> [return: bb17, unwind terminate(cleanup)];"""),
        19: (True, """switchInt(copy _32) -> [0: bb17, otherwise: bb18];"""),
        20: (False, """goto -> bb16;"""),
    },
    'sameHeight': {
        0: (False, """_4 = copy ((*_1).20: u64);
_3 = Eq(move _4, copy _2);
switchInt(move _3) -> [0: bb3, otherwise: bb1];"""),
        1: (False, """_5 = copy ((*_1).19: bool);
switchInt(move _5) -> [0: bb2, otherwise: bb3];"""),
        2: (False, """_6 = &((*_1).11: std::option::Option<api::HaltReason>);
_0 = std::option::Option::<HaltReason>::is_none(move _6) -> [return: bb4, unwind continue];"""),
        3: (False, """_0 = const false;
goto -> bb4;"""),
        4: (False, """return;"""),
    },
    'signer': {
        0: (False, """_2 = copy ((*_1).31: std::option::Option<machine::Me>);
_3 = {closure@crates/iroha_sumeragi/src/machine/mod.rs:749:24: 749:28} { self: copy _1 };
_0 = std::option::Option::<Me>::filter::<{closure@crates/iroha_sumeragi/src/machine/mod.rs:749:24: 749:28}>(move _2, move _3) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'signs': {
        0: (False, """_3 = copy ((*_2).2: bool);
switchInt(move _3) -> [0: bb2, otherwise: bb1];"""),
        1: (False, """_5 = no_retag copy (_1.0: &machine::Core);
_4 = copy ((*_5).19: bool);
_0 = Not(move _4);
goto -> bb3;"""),
        2: (False, """_0 = const false;
goto -> bb3;"""),
        3: (False, """return;"""),
    },
    'coreSize': {
        0: (False, """_2 = &(((*_1).22: types::HeightConfig).1: types::Committee);
_0 = Committee::n(move _2) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'committeeSize': {
        0: (False, """_2 = &((*_1).0: std::vec::Vec<types::PublicKey>);
_0 = std::vec::Vec::<types::PublicKey>::len(move _2) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'faultCount': {
        0: (False, """_2 = Committee::n(copy _1) -> [return: bb1, unwind continue];"""),
        1: (False, """_0 = fault_threshold(move _2) -> [return: bb2, unwind continue];"""),
        2: (False, """return;"""),
    },
    'quorumSize': {
        0: (False, """_2 = Committee::n(copy _1) -> [return: bb1, unwind continue];"""),
        1: (False, """_0 = quorum(move _2) -> [return: bb2, unwind continue];"""),
        2: (False, """return;"""),
    },
}

_OBSERVER_OPS = {
    'try_prepare': (55, frozenset("""((*_1).37: std::option::Option<u64>) = move _54;
((*_64).7: std::option::Option<safety::RecordedVote>) = move _70;
((*_64).8: std::option::Option<types::signatures::IndividualWire>) = move _69;
_10 = &_6;
_11 = std::option::Option::<SafetyRecord>::is_none(move _12) -> [return: bb?, unwind continue];
_12 = &((*_1).32: std::option::Option<safety::SafetyRecord>);
_13 = std::option::Option::<Vote>::is_some(move _14) -> [return: bb?, unwind continue];
_14 = &(((*_1).40: machine::Mine).1: std::option::Option<message::Vote>);
_15 = copy ((_16 as Some).0: types::Hash32);
_16 = std::option::Option::<&machine::Held>::map::<Hash32, {closure@crates/iroha_sumeragi/src/machine/proposal.rs:509:18: 509:24}>(move _17, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/proposal.rs:509:18: 509:24}) -> [return: bb?, unwind continue];
_17 = std::option::Option::<&machine::Held>::filter::<{closure@crates/iroha_sumeragi/src/machine/proposal.rs:508:21: 508:27}>(move _18, move _20) -> [return: bb?, unwind continue];
_18 = std::option::Option::<machine::Held>::as_ref(move _19) -> [return: bb?, unwind continue];
_19 = &((*_1).34: std::option::Option<machine::Held>);
_2 = copy ((_3 as Some).0: machine::Me);
_20 = {closure@crates/iroha_sumeragi/src/machine/proposal.rs:508:21: 508:27} { view: move _21 };
_21 = &_6;
_22 = discriminant(_16);
_23 = BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>(move _24, copy _25) -> [return: bb?, unwind continue];
_24 = &((*_1).61: std::collections::BTreeMap<types::Hash32, availability::artifact::custody::AvailableBody>);
_25 = &_15;
_26 = move ((((_27 as Some).0: machine::ExecState) as Valid).0: prepare_admission::ExecutionAdmission);
_27 = std::option::Option::<&ExecState>::cloned(move _28) -> [return: bb?, unwind continue];
_28 = BTreeMap::<Hash32, ExecState>::get::<Hash32>(move _29, copy _30) -> [return: bb?, unwind continue];
_29 = &((*_1).62: std::collections::BTreeMap<types::Hash32, machine::ExecState>);
_3 = Core::signer(move _4) -> [return: bb?, unwind continue];
_30 = &_15;
_31 = discriminant(((_27 as Some).0: machine::ExecState));
_32 = discriminant(_27);
_33 = ExecutionAdmission::result(move _34) -> [return: bb?, unwind: bb?];
_34 = &_26;
_35 = std::option::Option::<RecordedVote>::is_some_and::<{closure@crates/iroha_sumeragi/src/machine/proposal.rs:525:26: 525:36}>(move _36, move _39) -> [return: bb?, unwind: bb?];
_36 = std::option::Option::<&SafetyRecord>::and_then::<RecordedVote, {closure@crates/iroha_sumeragi/src/machine/proposal.rs:524:23: 524:26}>(move _37, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/proposal.rs:524:23: 524:26}) -> [return: bb?, unwind: bb?];
_37 = std::option::Option::<SafetyRecord>::as_ref(move _38) -> [return: bb?, unwind: bb?];
_38 = &((*_1).32: std::option::Option<safety::SafetyRecord>);
_39 = {closure@crates/iroha_sumeragi/src/machine/proposal.rs:525:26: 525:36} { view: move _40, bh: move _41, result: move _42 };
_4 = &(*_1);
_40 = &_6;
_41 = &_15;
_42 = &_33;
_43 = <std::slice::Iter<'_, Hash32> as Iterator>::any::<{closure@crates/iroha_sumeragi/src/machine/proposal.rs:534:50: 534:53}>(move _44, move _50) -> [return: bb?, unwind: bb?];
_44 = &mut _45;
_45 = core::slice::<impl [Hash32]>::iter(copy _46) -> [return: bb?, unwind: bb?];
_46 = <std::vec::Vec<Hash32> as Deref>::deref(move _47) -> [return: bb?, unwind: bb?];
_47 = &_48;
_48 = proposal::<impl Core>::certified_results(move _49, copy _15) -> [return: bb?, unwind: bb?];
_49 = &(*_1);
_5 = discriminant(_3);
_50 = {closure@crates/iroha_sumeragi/src/machine/proposal.rs:534:50: 534:53} { result: move _51 };
_51 = &_33;
_52 = std::option::Option::<u64>::is_none(move _53) -> [return: bb?, unwind: bb?];
_53 = &((*_1).37: std::option::Option<u64>);
_54 = std::option::Option::<u64>::Some(move _55);
_55 = copy ((*_1).12: u64);
_56 = Round::in_set_a(move _57, move _58) -> [return: bb?, unwind: bb?];
_57 = &((*_1).24: topology::Round);
_58 = copy (_2.1: u32);
_59 = Lt(move _60, const 1_u8);
_6 = copy ((*_1).21: u64);
_60 = copy ((*_1).35: u8);
_61 = std::option::Option::<SafetyRecord>::as_mut(move _62) -> [return: bb?, unwind: bb?];
_62 = &mut ((*_1).32: std::option::Option<safety::SafetyRecord>);
_63 = discriminant(_61);
_64 = move ((_61 as Some).0: &mut safety::SafetyRecord);
_65 = std::option::Option::<RecordedVote>::is_none_or::<{closure@crates/iroha_sumeragi/src/machine/proposal.rs:546:42: 546:52}>(move _66, move _67) -> [return: bb?, unwind: bb?];
_66 = copy ((*_64).7: std::option::Option<safety::RecordedVote>);
_67 = {closure@crates/iroha_sumeragi/src/machine/proposal.rs:546:42: 546:52} { view: move _68 };
_68 = &_6;
_69 = std::option::Option::<IndividualWire>::None;
_7 = std::option::Option::<u64>::is_some_and::<{closure@crates/iroha_sumeragi/src/machine/proposal.rs:495:42: 495:45}>(move _8, move _9) -> [return: bb?, unwind continue];
_70 = std::option::Option::<RecordedVote>::Some(move _71);
_71 = RecordedVote { view: copy _6, block_hash: copy _15, result: copy _33 };
_72 = Core::persist(copy _1) -> [return: bb?, unwind: bb?];
_73 = votes::<impl Core>::cast_vote(copy _1, copy _2, move _74, move _75) -> [return: bb?, unwind: bb?];
_74 = VoteKind::Prepare;
_75 = (copy _15, copy _33);
_76 = discriminant(_27);
_77 = discriminant(_27);
_8 = copy ((*_1).33: std::option::Option<u64>);
_9 = {closure@crates/iroha_sumeragi/src/machine/proposal.rs:495:42: 495:45} { view: move _10 };
drop(((*_64).8: std::option::Option<types::signatures::IndividualWire>)) -> [return: bb?, unwind: bb?];
drop(_26) -> [return: bb?, unwind continue];
drop(_26) -> [return: bb?, unwind terminate(cleanup)];
drop(_48) -> [return: bb?, unwind terminate(cleanup)];
drop(_48) -> [return: bb?, unwind: bb?];
goto -> bb?;
resume;
return;
switchInt(move _11) -> [0: bb?, otherwise: bb?];
switchInt(move _13) -> [0: bb?, otherwise: bb?];
switchInt(move _22) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _23) -> [0: bb?, otherwise: bb?];
switchInt(move _31) -> [1: bb?, otherwise: bb?];
switchInt(move _32) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _35) -> [0: bb?, otherwise: bb?];
switchInt(move _43) -> [0: bb?, otherwise: bb?];
switchInt(move _5) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _52) -> [0: bb?, otherwise: bb?];
switchInt(move _56) -> [0: bb?, otherwise: bb?];
switchInt(move _59) -> [0: bb?, otherwise: bb?];
switchInt(move _63) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _65) -> [0: bb?, otherwise: bb?];
switchInt(move _7) -> [0: bb?, otherwise: bb?];
switchInt(move _76) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _77) -> [1: bb?, 0: bb?, otherwise: bb?];
unreachable;""".splitlines())),
    'try_commit': (19, frozenset("""_10 = &_6;
_11 = std::option::Option::<Vote>::is_some(move _12) -> [return: bb?, unwind continue];
_12 = &(((*_1).40: machine::Mine).2: std::option::Option<message::Vote>);
_13 = std::option::Option::<SafetyRecord>::is_none(move _14) -> [return: bb?, unwind continue];
_14 = &((*_1).32: std::option::Option<safety::SafetyRecord>);
_15 = copy (((_17 as Some).0: (types::Hash32, types::Hash32)).0: types::Hash32);
_16 = copy (((_17 as Some).0: (types::Hash32, types::Hash32)).1: types::Hash32);
_17 = std::option::Option::<&Qc>::map::<(Hash32, Hash32), {closure@crates/iroha_sumeragi/src/machine/votes.rs:340:18: 340:21}>(move _18, const ZeroSized: {closure@crates/iroha_sumeragi/src/machine/votes.rs:340:18: 340:21}) -> [return: bb?, unwind continue];
_18 = std::option::Option::<&Qc>::filter::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:339:21: 339:24}>(move _19, move _21) -> [return: bb?, unwind continue];
_19 = std::option::Option::<Qc>::as_ref(move _20) -> [return: bb?, unwind continue];
_2 = copy ((_3 as Some).0: machine::Me);
_20 = &((*_1).56: std::option::Option<message::Qc>);
_21 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:339:21: 339:24} { view: move _22 };
_22 = &_6;
_23 = discriminant(_17);
_24 = Round::in_set_a(move _25, move _26) -> [return: bb?, unwind continue];
_25 = &((*_1).24: topology::Round);
_26 = copy (_2.1: u32);
_27 = Lt(move _28, const 1_u8);
_28 = copy ((*_1).35: u8);
_29 = Core::persist(copy _1) -> [return: bb?, unwind continue];
_3 = Core::signer(move _4) -> [return: bb?, unwind continue];
_30 = votes::<impl Core>::cast_vote(copy _1, copy _2, move _31, move _32) -> [return: bb?, unwind continue];
_31 = VoteKind::Commit;
_32 = (copy _15, copy _16);
_4 = &(*_1);
_5 = discriminant(_3);
_6 = copy ((*_1).21: u64);
_7 = std::option::Option::<u64>::is_some_and::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:330:42: 330:45}>(move _8, move _9) -> [return: bb?, unwind continue];
_8 = copy ((*_1).33: std::option::Option<u64>);
_9 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:330:42: 330:45} { view: move _10 };
return;
switchInt(move _11) -> [0: bb?, otherwise: bb?];
switchInt(move _13) -> [0: bb?, otherwise: bb?];
switchInt(move _23) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _24) -> [0: bb?, otherwise: bb?];
switchInt(move _27) -> [0: bb?, otherwise: bb?];
switchInt(move _5) -> [1: bb?, 0: bb?, otherwise: bb?];
switchInt(move _7) -> [0: bb?, otherwise: bb?];
unreachable;""".splitlines())),
}


def bitmap_program(mir):
    """Lower normal paths of the physical byte writer, reader and spare-bit check.

    Byte operations use natural-number bitwise expressions; narrowing at the
    byte write uses UInt8.ofNat. Only shifts with a MIR-proved sub-byte count
    are supported. Failed mutable lookups return None with no write.
    """
    src = "crates/iroha_sumeragi/src/types.rs"
    prefix = r"^fn types::<impl at " + re.escape(src) + r":\d+:\d+: \d+:\d+>::"
    closures = {}
    for op in ("get", "set"):
        items = header_matches(mir, prefix + op + r"::\{closure#0\}\(_1: (\{closure@" + re.escape(src)
                              + r":\d+:\d+: \d+:\d+\})")
        if len(items) != 1:
            raise Unsupported("ambiguous Bitmap::" + op + " closure")
        closures[op] = items[0][1]
    signatures = {
        "new": "(_1: usize) -> types::Bitmap",
        "get": "(_1: &types::Bitmap, _2: u32) -> bool",
        "set": "(_1: &mut types::Bitmap, _2: u32) -> bool",
        "is_well_formed": "(_1: &types::Bitmap, _2: usize) -> bool",
    }
    for op, ptr in (("get", "&u8"), ("set", "&mut u8")):
        signatures[op + "::{closure#0}"] = f"(_1: {closures[op]}, _2: {ptr}) -> bool"
    bodies = {name: _CollectionBody(mir, name, sig, src) for name, sig in signatures.items()}

    def bad(x):
        raise Unsupported("unsupported bitmap operation: " + str(x))

    def execute(name, args):
        body = bodies[name]
        def expr(raw, regs):
            m = re.fullmatch(r"(?:copy |move |&)(_\d+)", raw)
            if m:
                return regs[m[1]]
            m = re.fullmatch(r"const (\d+)_(u8|usize)", raw)
            if m:
                return str(int(m[1]))
            if raw in {"const true", "const false"}:
                return raw[6:]
            m = re.fullmatch(r"(&mut |&)\(\(\*(_\d+)\)\.0: std::vec::Vec<u8>\)", raw)
            if m and regs[m[2]] == "bs":
                return "bs"
            m = re.fullmatch(r"(?:no_retag copy \((_\d+)\.0: &usize\)|copy \(\*(_\d+)\))", raw)
            if m:
                return regs[m[1] or m[2]]
            m = re.fullmatch(r"(\{closure@[^}]+\}) \{ index: move (_\d+) \}", raw)
            if m and m[1] == closures.get(name):
                return ("capture", regs[m[2]])
            m = re.fullmatch(r"(?:copy |&)\(\((_\d+) as Some\)\.0: &u8\)", raw)
            if m and regs[m[1]] == "bs.getLast?":
                return "byte.toNat"
            m = re.fullmatch(r"types::Bitmap\(move (_\d+)\)", raw)
            if m:
                return regs[m[1]]
            m = re.fullmatch(r"discriminant\((_\d+)\)", raw)
            if m and regs[m[1]] == "bs.getLast?":
                return ("lastTag", regs[m[1]])
            m = re.fullmatch(r"(Eq|Ne|Div|Rem|Shl|BitAnd|BitOr|BitXor|Lt)\((.+), (.+)\)", raw)
            if m:
                left, right = expr(m[2], regs), expr(m[3], regs)
                if not isinstance(left, str) or not isinstance(right, str):
                    return bad(raw)
                if m[1] in ("Div", "Rem") and (not right.isdecimal() or not 1 <= int(right) <= 8):
                    return bad(raw)
                if m[1] == "Shl" and (left != "1" or not re.fullmatch(r"\(i % [1-8]\)", right)):
                    return bad(raw)
                operation = {"Eq":"==", "Ne":"!=", "Div":"/", "Rem":"%", "Shl":"<<<",
                             "BitAnd":"&&&", "BitOr":"|||", "BitXor":"^^^", "Lt":"<"}[m[1]]
                return f"({left} {operation} {right})"
            return bad(raw)
        def call(symbol, arguments):
            a = arguments[0]
            if symbol == "core::num::<impl usize>::div_ceil" and len(arguments) == 2:
                k = arguments[1]
                if not k.isdecimal() or int(k) < 1:
                    return bad(k)
                return f"(({a} + {int(k)-1}) / {k})"
            if symbol == "std::vec::from_elem::<u8>" and len(arguments) == 2:
                return f"List.replicate {arguments[1]} ({a} : UInt8)"
            if symbol in {"<std::vec::Vec<u8> as Deref>::deref", "<std::vec::Vec<u8> as DerefMut>::deref_mut",
                          "usize_of"} and len(arguments) == 1:
                return a
            if symbol == "std::vec::Vec::<u8>::len" and arguments == ["bs"]:
                return "bs.length"
            if symbol == "core::slice::<impl [u8]>::last" and arguments == ["bs"]:
                return "bs.getLast?"
            if symbol == "core::num::<impl usize>::is_multiple_of" and len(arguments) == 2 and arguments[1].isdecimal():
                return f"({a} % {arguments[1]} == 0)"
            if symbol == "<&u8 as Shr<usize>>::shr" and len(arguments) == 2:
                off = arguments[1]
                if not re.fullmatch(r"\((?:n|i) % [1-8]\)", off):
                    return bad(off)
                return f"({a} >>> {off})"
            get_calls = {"core::slice::<impl [u8]>::get::<usize>": "read", "core::slice::<impl [u8]>::get_mut::<usize>": "write"}
            if symbol in get_calls and len(arguments) == 2 and a == "bs":
                return (get_calls[symbol], arguments[1])
            if name in closures and len(arguments) == 2:
                ptr = "&u8" if name == "get" else "&mut u8"
                expected = f"std::option::Option::<{ptr}>::is_some_and::<{closures[name]}>"
                f = arguments[1]
                expected_kind = "read" if name == "get" else "write"
                if symbol == expected and a[0] == expected_kind and f[0] == "capture":
                    result, store = execute(name + "::{closure#0}", [f[1], "byte.toNat"])
                    pos = a[1]
                    if name == "get" and store is None:
                        return f"bs[{pos}]?.any (fun byte => {result})"
                    if name == "set" and result == "true" and isinstance(store, str):
                        return f"bs[{pos}]?.map (fun byte => bs.set {pos} (UInt8.ofNat {store}))"
            return bad((symbol, arguments))

        def walk(block, regs, store=None, stack=()):
            if block not in body.blocks or block in stack or block in body.clean:
                return bad(block)
            body.seen.add(block)
            stack = (*stack, block)
            code = body.blocks[block]
            for line in code[:-1]:
                m = re.fullmatch(r"(_\d+) = (.+);", line)
                if m:
                    regs[m[1]] = expr(m[2], regs)
                    continue
                m = re.fullmatch(r"\(\*(_\d+)\) = (.+);", line)
                if m and name == "set::{closure#0}" and regs[m[1]] == "byte.toNat" and store is None:
                    store = expr(m[2], regs)
                    continue
                return bad(line)
            end = code[-1]
            if end == "return;":
                return regs["_0"], store
            m = re.fullmatch(r"goto -> (bb\d+);", end)
            if m:
                return walk(m[1], regs, store, stack)
            m = re.fullmatch(r"(_\d+) = (.+)\(([^()]*)\) -> \[return: (bb\d+), unwind continue\];", end)
            if m:
                regs[m[1]] = call(m[2], [expr(x, regs) for x in m[3].split(", ")])
                return walk(m[4], regs, store, stack)
            m = re.fullmatch(r'assert\((!?)(?:move|copy) (_\d+), "([^"]+)", copy (_\d+)\) -> \[success: (bb\d+), unwind continue\];', end)
            if m:
                guard = regs[m[2]]
                if m[1] == "!" and m[3] in {"attempt to divide `{}` by zero",
                        "attempt to calculate the remainder of `{}` with a divisor of zero"}:
                    good = re.fullmatch(r"\(([1-8]) == 0\)", guard)
                else:
                    good = (m[1] == "" and m[3] == "attempt to shift left by `{}`, which would overflow" and
                            re.fullmatch(r"\(\(i % [1-8]\) < 8\)", guard))
                if not good or m[4] not in regs:
                    return bad(end)
                return walk(m[5], regs, store, stack)
            m = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: (bb\d+), otherwise: (bb\d+)\];", end)
            if m and name == "is_well_formed" and store is None:
                no, _ = walk(m[2], dict(regs), None, stack)
                yes, _ = walk(m[3], dict(regs), None, stack)
                return f"(if {regs[m[1]]} then {yes} else {no})", None
            m = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[1: (bb\d+), 0: (bb\d+), otherwise: (bb\d+)\];", end)
            if (m and regs[m[1]] == ("lastTag", "bs.getLast?") and store is None and
                    body.blocks.get(m[4]) == ["unreachable;"]):
                body.seen.add(m[4])
                has, _ = walk(m[2], dict(regs), None, stack)
                empty, _ = walk(m[3], dict(regs), None, stack)
                return f"(match bs.getLast? with | some byte => {has} | none => {empty})", None
            return bad(end)
        try:
            result = walk("bb0", {f"_{i}": a for i, a in enumerate(args, 1)})
            body.finish()
            return result
        except (KeyError, TypeError, IndexError) as error:
            raise Unsupported("invalid bitmap operand in " + name) from error

    fresh, _ = execute("new", ["n"])
    get, _ = execute("get", ["bs", "i"])
    update, _ = execute("set", ["bs", "i"])
    well, _ = execute("is_well_formed", ["bs", "n"])
    return (f"def bitmapNew (n : Nat) : List UInt8 := {fresh}\n\n"
            f"def bitmapGet (bs : List UInt8) (i : Nat) : Bool :=\n  {get}\n\n"
            f"def bitmapSet (bs : List UInt8) (i : Nat) : Option (List UInt8) :=\n  {update}\n\n"
            f"def bitmapWell (n : Nat) (bs : List UInt8) : Bool :=\n  {well}\n")


def preimage_program(mir):
    """Compose append operations on the one byte vector in each encoder."""
    epoch_layout = fields(mir, "EpochId")
    insist({"epoch": 0, "context": 1}.items() <= epoch_layout.items(), "epoch layout")

    def constant_graph(name):
        hits = header_matches(mir, r"^const " + re.escape(name) + r": &\[u8\] = \{$")
        insist(len(hits) == 1, "tag constant")
        end = mir.find("\n}", hits[0].end())
        insist(end >= 0, "tag constant terminator")
        return caller_blocks(mir[hits[0].start():end + 2])

    tag = constant_graph("TAG_SIG")
    insist(set(tag) == {0} and not tag[0][0], "tag basic block")
    tag_ops = [s for s in tag[0][1] if not re.fullmatch(r"Storage(?:Live|Dead)\(_\d+\);", s)]
    literal = re.fullmatch(r'_2 = const b"([\x20-\x21\x23-\x5b\x5d-\x7e]*)";', tag_ops[0])
    insist(literal and tag_ops[1:] == ["_1 = &(*_2);",
           "_0 = move _1 as &[u8] (PointerCoercion(Unsize, Implicit));", "return;"], "tag byte literal")
    tag_bytes = list(literal[1].encode("ascii"))

    def regular_const_method(owner, name, signature):
        start = r"^fn [\w:]*<impl at " + re.escape(_CRYPTO_DIR + owner) + r":\d+:\d+: \d+:\d+>::"
        matches = header_matches(mir, start + re.escape(name + signature) + r" \{$")
        runtime = [hit for hit in matches if not mir.endswith("// MIR FOR CTFE\n", 0, hit.start())]
        insist(len(runtime) == 1, "runtime const method " + name)
        end = mir.find("\n}", runtime[0].end())
        insist(end >= 0, "unterminated " + name)
        return caller_blocks(mir[runtime[0].start():end + 2])

    graph = regular_const_method("message.rs", "byte", "(_1: VoteKind) -> u8")
    insist(set(graph) == set(range(5)) and graph[0] == (False, [
        "_2 = discriminant(_1);", "switchInt(move _2) -> [0: bb3, 1: bb2, otherwise: bb1];"
    ]) and graph[1] == (False, ["unreachable;"]) and graph[4] == (False, ["return;"]), "VoteKind dispatch")
    kind_bytes = []
    for arm in (3, 2):
        cleanup, ops = graph[arm]
        symbol = re.fullmatch(r"_0 = const preimage::(KIND_(?:PREPARE|COMMIT));", ops[0])
        insist(not cleanup and symbol and ops[1:] == ["goto -> bb4;"], "VoteKind value")
        num = header_matches(mir, "^const " + symbol[1] + r": u8 = const (\d+)_u8;$")
        insist(len(num) == 1 and int(num[0][1]) <= 255, "vote tag byte")
        kind_bytes.append(int(num[0][1]))
    hash_graph = regular_const_method("types.rs", "as_bytes", "(_1: &Hash32) -> &[u8; 32]")
    insist(hash_graph == {0: (False, ["_0 = &((*_1).0: [u8; 32]);", "return;"])}, "Hash32 bytes")
    signatures = {
        "epoch": ("put_epoch", "_1: &mut std::vec::Vec<u8>, _2: &EpochId", "()"),
        "prefix": ("signing_prefix", "_1: u8, _2: &Hash32, _3: &EpochId", "std::vec::Vec<u8>"),
        "vote": ("vote_preimage", "_1: VoteKind, _2: &Hash32, _3: &EpochId, _4: u64, "
                 "_5: u64, _6: &Hash32, _7: &Hash32", "std::vec::Vec<u8>"),
    }
    graphs = {k: caller_blocks(_crypto_item(mir, "", name, re.escape(args), result)[0])
              for k, (name, args, result) in signatures.items()}

    # A vector of append segments is a mutable object. References and casts
    # alias that very object. Typed field wrappers keep scalars distinct from
    # encoded byte segments and prevent a splice through the wrong operand.
    def as_type(term, typ):
        insist(isinstance(term, tuple) and term[0] == typ, f"expected {typ}, got {term}")
        return term[1]

    def execute(owner, args):
        graph = graphs[owner]
        env = {f"_{i}": arg for i, arg in enumerate(args, 1)}
        def read(op):
            ref = re.fullmatch(r"(?:copy |move |&mut |&)(_\d+)(?: as &\[u8\] \(PointerCoercion\(Unsize, Implicit\)\))?", op)
            if ref:
                insist(ref[1] in env, "uninitialized encoder operand " + op)
                return env[ref[1]]
            if op == "const preimage::TAG_SIG":
                return ("bytes", str(tag_bytes))
            if re.fullmatch(r"const \d+_usize", op):
                return ("size", op)
            field = re.fullmatch(r"(?:copy |&)\(\(\*(_\d+)\)\.(0: u64|1: types::Hash32)\)", op)
            if field:
                insist(as_type(env[field[1]], "epoch") == "v", "epoch instance")
                return ("u64", "v.epoch") if field[2].startswith("0") else ("hash", "v.epochContext")
            raise Unsupported("unrecognized encoder operand " + op)

        def invoke(name, argv):
            if name == "std::vec::Vec::<u8>::with_capacity" and len(argv) == 1:
                as_type(argv[0], "size")
                return ("vec", [])
            if name == "VoteKind::byte" and len(argv) == 1:
                return ("byte", "compiledKindByte " + as_type(argv[0], "kind"))
            if name == "core::num::<impl u64>::to_be_bytes" and len(argv) == 1:
                return ("bytes", "VotePreimage.be64 " + as_type(argv[0], "u64"))
            if name == "Hash32::as_bytes" and len(argv) == 1:
                return ("bytes", as_type(argv[0], "hash") + ".toList")
            if name == "std::vec::Vec::<u8>::extend_from_slice" and len(argv) == 2:
                as_type(argv[0], "vec").append(as_type(argv[1], "bytes"))
                return ("unit", None)
            if name == "std::vec::Vec::<u8>::push" and len(argv) == 2:
                as_type(argv[0], "vec").append("[" + as_type(argv[1], "byte") + "]")
                return ("unit", None)
            if owner == "vote" and name == "signing_prefix" and len(argv) == 3:
                return execute("prefix", argv)
            if owner == "prefix" and name == "put_epoch" and len(argv) == 2:
                return execute("epoch", argv)
            raise Unsupported("unrecognized encoder call " + name)

        normal = {i for i, (clean, _) in graph.items() if not clean}
        clean = set(graph) - normal
        visited = set()
        cleanup_heads = set()
        block = 0
        while block not in visited:
            insist(block in normal, "encoder normal edge")
            visited.add(block)
            ops = graph[block][1]
            for stmt in ops[:-1]:
                bind = re.fullmatch(r"(_\d+) = (.+);", stmt)
                insist(bind, "unsupported encoder statement " + stmt)
                env[bind[1]] = read(bind[2])
            if ops[-1] == "return;":
                break
            call = re.fullmatch(r"(_\d+) = ([\w:<> ]+)\(([^()]*)\) -> \[return: bb(\d+), unwind( continue|: bb\d+)\];", ops[-1])
            insist(call, "unsupported encoder terminator " + ops[-1])
            env[call[1]] = invoke(call[2], [read(arg) for arg in call[3].split(", ")])
            if call[5] != " continue":
                cleanup_heads.add(int(call[5].split("bb")[1]))
            block = int(call[4])
        else:
            raise Unsupported("cycle in byte append program")
        insist(visited == normal, "extra encoder basic block")
        cleaned = set()
        for entry in cleanup_heads:
            insist(entry in clean, "unknown cleanup edge")
            ops = graph[entry][1]
            drop = re.fullmatch(r"drop\((_\d+)\) -> \[return: bb(\d+), unwind terminate\(cleanup\)\];", ops[0])
            insist(len(ops) == 1 and drop and drop[1] in env, "encoder cleanup drop")
            as_type(env[drop[1]], "vec")
            tail = int(drop[2])
            insist(tail in clean and graph[tail][1] == ["resume;"], "encoder unwind")
            cleaned.update((entry, tail))
        insist(clean == cleaned, "uninterpreted encoder cleanup")
        return env.get("_0", ("unit", None))

    program = execute("vote", [("kind", "v.kind"), ("hash", "v.instanceId"), ("epoch", "v"),
                              ("u64", "v.height"), ("u64", "v.view"), ("hash", "v.blockHash"),
                              ("hash", "v.result")])
    segments = as_type(program, "vec")
    return (f"def compiledKindByte : VotePool.Kind → UInt8\n"
            f"  | .prepare => {kind_bytes[0]}\n  | .commit => {kind_bytes[1]}\n\n"
            f"def voteBytes (v : VotePreimage.Fields) : List UInt8 :=\n  "
            + " ++\n  ".join(segments + ["[]"]) + "\n")


def program(mir):
    pieces = [collection_program(mir), bitmap_program(mir), preimage_program(mir), crypto_program(mir),
              observer_program(mir), callers_program(mir)]
    return ("-- Generated by scripts/formal/sumeragi_pool_mir.py\n"
            "import Sumeragi.ReceivedQuorum\nimport Sumeragi.VotePreimage\n\nnamespace Sumeragi.CompiledPoolProgram\n"
            "open VotePool\n\n" + "\n\n".join(pieces) + "\nend Sumeragi.CompiledPoolProgram\n")


generate = program


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path, help="use retained reducer library MIR")
    args = parser.parse_args(argv)
    try:
        source = args.mir.read_text() if args.mir else mir_reader.compile_mir()
        expected = program(source)
        previous = OUTPUT.read_text() if OUTPUT.exists() else None
        if args.write:
            if expected != previous:
                OUTPUT.write_text(expected)
        elif expected != previous:
            raise Unsupported("generated CompiledPoolProgram.lean differs")
    except Unsupported as error:
        print(error)
        return 1
    print("compiled vote-pool program matches reducer MIR")
    return 0


# Reviewed MIR block idioms. The decoder separates each comparison, normal
# edge, switch and unwind edge before symbolic execution.
CALLER_BLOCKS = {
    'on_vote': {
        0: (False, """_89 = const false;
_90 = const false;
_88 = const false;
_89 = const true;
_3 = copy ((*_1).21: u64);
_6 = copy (_2.4: u64);
_7 = core::num::<impl u64>::saturating_add(copy _3, const 1_u64) -> [return: bb1, unwind: bb57];"""),
        1: (False, """_5 = Le(move _6, move _7);
switchInt(move _5) -> [0: bb3, otherwise: bb2];"""),
        2: (False, """_9 = copy (_2.4: u64);
_8 = core::num::<impl u64>::saturating_add(move _9, const 1_u64) -> [return: bb4, unwind: bb57];"""),
        3: (False, """_4 = const false;
goto -> bb5;"""),
        4: (False, """_4 = Ge(move _8, copy _3);
goto -> bb5;"""),
        5: (False, """_11 = copy (_2.3: u64);
_12 = copy ((*_1).20: u64);
_10 = Ne(move _11, move _12);
switchInt(move _10) -> [0: bb6, otherwise: bb44];"""),
        6: (False, """_13 = copy _4;
switchInt(move _13) -> [0: bb44, otherwise: bb7];"""),
        7: (False, """_16 = copy (_2.7: u32);
_15 = usize_of(move _16) -> [return: bb8, unwind: bb57];"""),
        8: (False, """_18 = &(*_1);
_17 = Core::n(move _18) -> [return: bb9, unwind: bb57];"""),
        9: (False, """_14 = Ge(move _15, move _17);
switchInt(move _14) -> [0: bb10, otherwise: bb44];"""),
        10: (False, """_20 = &(_2.0: message::VoteKind);
_21 = const machine::votes::<impl machine::Core>::on_vote::promoted[0];
_19 = <VoteKind as PartialEq>::eq(move _20, move _21) -> [return: bb11, unwind: bb57];"""),
        11: (False, """switchInt(move _19) -> [0: bb30, otherwise: bb12];"""),
        12: (False, """_25 = &(*_1);
_24 = Core::my_index(move _25) -> [return: bb13, unwind: bb57];"""),
        13: (False, """_23 = &_24;
_29 = &(*_1);
_30 = copy (_2.4: u64);
_28 = Core::proxy_tail_of(move _29, move _30) -> [return: bb14, unwind: bb57];"""),
        14: (False, """_27 = std::option::Option::<u32>::Some(move _28);
_26 = &_27;
_22 = <std::option::Option<u32> as PartialEq>::eq(move _23, move _26) -> [return: bb15, unwind: bb57];"""),
        15: (False, """switchInt(move _22) -> [0: bb30, otherwise: bb16];"""),
        16: (False, """_34 = copy (_2.7: u32);
_33 = std::option::Option::<u32>::Some(move _34);
_32 = &_33;
_37 = &(*_1);
_36 = Core::my_index(move _37) -> [return: bb17, unwind: bb57];"""),
        17: (False, """_35 = &_36;
_31 = <std::option::Option<u32> as PartialEq>::ne(move _32, move _35) -> [return: bb18, unwind: bb57];"""),
        18: (False, """switchInt(move _31) -> [0: bb30, otherwise: bb19];"""),
        19: (False, """_40 = &((*_1).56: std::option::Option<message::Qc>);
_39 = <std::option::Option<Qc> as Clone>::clone(move _40) -> [return: bb20, unwind: bb57];"""),
        20: (False, """_42 = &(_2.4: u64);
_41 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:122:60: 122:64} { x: move _42 };
_38 = std::option::Option::<Qc>::filter::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:122:60: 122:64}>(move _39, move _41) -> [return: bb21, unwind: bb57];"""),
        21: (False, """_43 = discriminant(_38);
switchInt(move _43) -> [1: bb22, 0: bb30, otherwise: bb58];"""),
        22: (False, """_90 = const true;
_44 = move ((_38 as Some).0: message::Qc);
_46 = &mut ((*_1).53: std::collections::BTreeSet<(u64, u32)>);
_48 = copy (_2.4: u64);
_49 = copy (_2.7: u32);
_47 = (move _48, move _49);
_45 = BTreeSet::<(u64, u32)>::insert(move _46, move _47) -> [return: bb23, unwind: bb55];"""),
        23: (False, """switchInt(move _45) -> [0: bb28, otherwise: bb24];"""),
        24: (False, """_51 = &(*_1);
_52 = copy (_2.7: u32);
_50 = Core::member_key(move _51, move _52) -> [return: bb25, unwind: bb55];"""),
        25: (False, """_53 = discriminant(_50);
switchInt(move _53) -> [1: bb26, 0: bb28, otherwise: bb58];"""),
        26: (False, """_54 = move ((_50 as Some).0: types::PublicKey);
_90 = const false;
_57 = move _44;
_56 = WireMessage::Qc(move _57);
_55 = Core::send(copy _1, copy _54, move _56) -> [return: bb27, unwind: bb55];"""),
        27: (False, """_90 = const false;
goto -> bb30;"""),
        28: (False, """drop(_44) -> [return: bb29, unwind: bb57];"""),
        29: (False, """_90 = const false;
goto -> bb30;"""),
        30: (False, """_60 = &((*_1).54: machine::votes::Pools);
_61 = copy (_2.0: message::VoteKind);
_62 = copy (_2.4: u64);
_63 = copy (_2.7: u32);
_59 = Pools::get(move _60, move _61, move _62, move _63) -> [return: bb31, unwind: bb57];"""),
        31: (False, """_58 = std::option::Option::<&Vote>::cloned(move _59) -> [return: bb32, unwind: bb57];"""),
        32: (False, """_88 = const true;
_66 = &_58;
_65 = std::option::Option::<Vote>::as_ref(move _66) -> [return: bb33, unwind: bb53];"""),
        33: (False, """_68 = &_2;
_67 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:130:38: 130:43} { x: move _68 };
_64 = std::option::Option::<&Vote>::is_some_and::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:130:38: 130:43}>(move _65, move _67) -> [return: bb34, unwind: bb53];"""),
        34: (False, """switchInt(move _64) -> [0: bb35, otherwise: bb49];"""),
        35: (False, """_74 = &(*_1);
_75 = &((*_1).22: types::HeightConfig);
_73 = Core::verifier(move _74, copy _75) -> [return: bb36, unwind: bb53];"""),
        36: (False, """_72 = &_73;
_76 = &_2;
_71 = Verifier::<'_>::verify_vote(move _72, copy _76) -> [return: bb37, unwind: bb53];"""),
        37: (False, """_70 = &_71;
_69 = std::result::Result::<(), CertError>::is_err(move _70) -> [return: bb38, unwind: bb53];"""),
        38: (False, """switchInt(move _69) -> [0: bb39, otherwise: bb49];"""),
        39: (False, """_77 = discriminant(_58);
switchInt(move _77) -> [1: bb41, 0: bb40, otherwise: bb58];"""),
        40: (False, """_87 = &_2;
_86 = votes::<impl Core>::pool_insert(copy _1, copy _87) -> [return: bb42, unwind: bb53];"""),
        41: (False, """_88 = const false;
_78 = move ((_58 as Some).0: message::Vote);
_81 = copy (_2.0: message::VoteKind);
_82 = copy (_2.4: u64);
_83 = copy (_2.7: u32);
_80 = EvKey::Vote(move _81, move _82, move _83);
_89 = const false;
_85 = move _2;
_84 = Evidence::VoteEquivocation(copy _78, move _85);
_79 = Core::report(copy _1, move _80, move _84) -> [return: bb59, unwind: bb53];"""),
        42: (False, """_88 = const false;
drop(_2) -> [return: bb45, unwind continue];"""),
        43: (False, """_88 = const false;
goto -> bb44;"""),
        44: (False, """switchInt(copy _89) -> [0: bb45, otherwise: bb50];"""),
        45: (False, """return;"""),
        46: (True, """resume;"""),
        47: (False, """switchInt(copy _88) -> [0: bb43, otherwise: bb48];"""),
        48: (False, """drop(((_58 as Some).0: message::Vote)) -> [return: bb43, unwind: bb57];"""),
        49: (False, """_91 = discriminant(_58);
switchInt(move _91) -> [1: bb47, 0: bb43, otherwise: bb58];"""),
        50: (False, """drop(_2) -> [return: bb45, unwind continue];"""),
        51: (True, """switchInt(copy _88) -> [0: bb57, otherwise: bb52];"""),
        52: (True, """drop(((_58 as Some).0: message::Vote)) -> [return: bb57, unwind terminate(cleanup)];"""),
        53: (True, """_92 = discriminant(_58);
switchInt(move _92) -> [1: bb51, otherwise: bb57];"""),
        54: (True, """drop(_44) -> [return: bb57, unwind terminate(cleanup)];"""),
        55: (True, """switchInt(copy _90) -> [0: bb57, otherwise: bb54];"""),
        56: (True, """drop(_2) -> [return: bb46, unwind terminate(cleanup)];"""),
        57: (True, """switchInt(copy _89) -> [0: bb46, otherwise: bb56];"""),
        58: (False, """unreachable;"""),
        59: (False, """goto -> bb49;"""),
    },
    'pool_insert': {
        0: (False, """_6 = &((*_1).54: machine::votes::Pools);
_7 = copy ((*_2).0: message::VoteKind);
_8 = copy ((*_2).4: u64);
_9 = copy ((*_2).7: u32);
_5 = Pools::get(move _6, move _7, move _8, move _9) -> [return: bb1, unwind continue];"""),
        1: (False, """_4 = &_5;
_3 = std::option::Option::<&Vote>::is_some(move _4) -> [return: bb2, unwind continue];"""),
        2: (False, """switchInt(move _3) -> [0: bb3, otherwise: bb19];"""),
        3: (False, """_11 = &mut ((*_1).54: machine::votes::Pools);
_12 = <Vote as Clone>::clone(copy _2) -> [return: bb4, unwind continue];"""),
        4: (False, """_10 = Pools::insert(move _11, move _12) -> [return: bb5, unwind continue];"""),
        5: (False, """_13 = copy ((*_1).20: u64);
_15 = &(((*_1).22: types::HeightConfig).1: types::Committee);
_14 = Committee::f(move _15) -> [return: bb6, unwind continue];"""),
        6: (False, """_17 = copy ((*_2).4: u64);
_18 = copy ((*_1).21: u64);
_16 = Eq(move _17, move _18);
switchInt(move _16) -> [0: bb18, otherwise: bb7];"""),
        7: (False, """_20 = copy ((*_1).35: u8);
_19 = Lt(move _20, const 2_u8);
switchInt(move _19) -> [0: bb18, otherwise: bb8];"""),
        8: (False, """_24 = &(*_1);
_23 = Core::my_index(move _24) -> [return: bb9, unwind continue];"""),
        9: (False, """_22 = &_23;
_28 = &((*_1).24: topology::Round);
_27 = Round::proxy_tail(move _28) -> [return: bb10, unwind continue];"""),
        10: (False, """_26 = std::option::Option::<u32>::Some(move _27);
_25 = &_26;
_21 = <std::option::Option<u32> as PartialEq>::ne(move _22, move _25) -> [return: bb11, unwind continue];"""),
        11: (False, """switchInt(move _21) -> [0: bb18, otherwise: bb12];"""),
        12: (False, """_31 = &((*_1).54: machine::votes::Pools);
_32 = copy ((*_1).21: u64);
_34 = &(*_1);
_33 = Core::my_index(move _34) -> [return: bb13, unwind continue];"""),
        13: (False, """_30 = Pools::signers_in_view(move _31, move _32, move _33) -> [return: bb14, unwind continue];"""),
        14: (False, """_29 = Gt(move _30, copy _14);
switchInt(move _29) -> [0: bb18, otherwise: bb15];"""),
        15: (False, """_35 = votes::<impl Core>::raise_stage(copy _1, const 2_u8) -> [return: bb16, unwind continue];"""),
        16: (False, """_37 = &(*_1);
_36 = Core::same_height(move _37, copy _13) -> [return: bb17, unwind continue];"""),
        17: (False, """switchInt(move _36) -> [0: bb19, otherwise: bb18];"""),
        18: (False, """_38 = votes::<impl Core>::try_form_qc(copy _1, copy _2) -> [return: bb19, unwind continue];"""),
        19: (False, """return;"""),
    },
    'try_form_qc': {
        0: (False, """_44 = const false;
_4 = &((*_2).0: message::VoteKind);
_5 = const machine::votes::<impl machine::Core>::try_form_qc::promoted[0];
_3 = <VoteKind as PartialEq>::eq(move _4, move _5) -> [return: bb1, unwind continue];"""),
        1: (False, """switchInt(move _3) -> [0: bb5, otherwise: bb2];"""),
        2: (False, """_8 = &((*_1).56: std::option::Option<message::Qc>);
_7 = std::option::Option::<Qc>::as_ref(move _8) -> [return: bb3, unwind continue];"""),
        3: (False, """_9 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:174:78: 174:82} { x: copy _2 };
_6 = std::option::Option::<&Qc>::is_some_and::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:174:78: 174:82}>(move _7, move _9) -> [return: bb4, unwind continue];"""),
        4: (False, """switchInt(move _6) -> [0: bb5, otherwise: bb27];"""),
        5: (False, """_11 = &((*_1).54: machine::votes::Pools);
_10 = Pools::matching(move _11, copy _2) -> [return: bb6, unwind continue];"""),
        6: (False, """_13 = &(((*_1).22: types::HeightConfig).1: types::Committee);
_12 = Committee::q(move _13) -> [return: bb7, unwind: bb28];"""),
        7: (False, """_16 = &_10;
_15 = std::vec::Vec::<&Vote>::len(move _16) -> [return: bb8, unwind: bb28];"""),
        8: (False, """_14 = Lt(move _15, copy _12);
switchInt(move _14) -> [0: bb9, otherwise: bb26];"""),
        9: (False, """_18 = &mut _10;
_17 = std::vec::Vec::<&Vote>::truncate(move _18, copy _12) -> [return: bb10, unwind: bb28];"""),
        10: (False, """_43 = no_retag copy ((*_1).1: std::boxed::Box<dyn crypto::Crypto>);
_45 = copy (_43.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute);
_21 = &(*_45);
_23 = &(*_1);
_22 = Core::n(move _23) -> [return: bb11, unwind: bb28];"""),
        11: (False, """_25 = &_10;
_24 = <std::vec::Vec<&Vote> as Deref>::deref(copy _25) -> [return: bb12, unwind: bb28];"""),
        12: (False, """_20 = form_qc(copy _21, move _22, copy _24) -> [return: bb13, unwind: bb28];"""),
        13: (False, """_27 = discriminant(_20);
switchInt(move _27) -> [0: bb17, 1: bb15, otherwise: bb14];"""),
        14: (False, """unreachable;"""),
        15: (False, """_26 = discriminant(((_20 as Err).0: crypto::FormError));
switchInt(move _26) -> [4: bb16, otherwise: bb25];"""),
        16: (False, """_29 = copy ((((_20 as Err).0: crypto::FormError) as AggregationFailed).0: crypto::AggregationError);
_33 = discriminant(((*_2).0: message::VoteKind));
switchInt(move _33) -> [0: bb19, 1: bb18, otherwise: bb14];"""),
        17: (False, """_28 = move ((_20 as Ok).0: message::Qc);
_44 = const true;
_19 = move _28;
_37 = &_19;
_36 = Core::cache_cert_qc(copy _1, copy _37) -> [return: bb21, unwind: bb31];"""),
        18: (False, """_32 = CertificateKind::Commit;
goto -> bb20;"""),
        19: (False, """_32 = CertificateKind::Prepare;
goto -> bb20;"""),
        20: (False, """_34 = copy ((*_2).3: u64);
_35 = copy ((*_2).4: u64);
_31 = LocalFault::AggregationFailed { kind: move _32, height: move _34, view: move _35, error: copy _29 };
_30 = Core::local_fault(copy _1, move _31) -> [return: bb32, unwind: bb28];"""),
        21: (False, """_38 = discriminant((_19.0: message::VoteKind));
switchInt(move _38) -> [0: bb23, 1: bb22, otherwise: bb14];"""),
        22: (False, """_44 = const false;
_41 = move _19;
_42 = Via::Formed;
_0 = round::<impl Core>::commit_height(copy _1, move _41, move _42) -> [return: bb33, unwind: bb31];"""),
        23: (False, """_44 = const false;
_39 = move _19;
_40 = PqcVia::Formed;
_0 = votes::<impl Core>::on_qc(copy _1, move _39, move _40) -> [return: bb34, unwind: bb31];"""),
        24: (False, """_44 = const false;
drop(_10) -> [return: bb27, unwind continue];"""),
        25: (False, """_44 = const false;
goto -> bb26;"""),
        26: (False, """drop(_10) -> [return: bb27, unwind continue];"""),
        27: (False, """return;"""),
        28: (True, """drop(_10) -> [return: bb29, unwind terminate(cleanup)];"""),
        29: (True, """resume;"""),
        30: (True, """drop(_19) -> [return: bb28, unwind terminate(cleanup)];"""),
        31: (True, """switchInt(copy _44) -> [0: bb28, otherwise: bb30];"""),
        32: (False, """goto -> bb25;"""),
        33: (False, """goto -> bb24;"""),
        34: (False, """goto -> bb24;"""),
    },
    'raise_stage': {
        0: (False, """_46 = const false;
_4 = copy ((*_1).35: u8);
_3 = Le(copy _2, move _4);
switchInt(move _3) -> [0: bb1, otherwise: bb28];"""),
        1: (False, """_5 = copy ((*_1).19: bool);
switchInt(move _5) -> [0: bb2, otherwise: bb28];"""),
        2: (False, """((*_1).35: u8) = copy _2;
_9 = &(((*_1).40: machine::Mine).1: std::option::Option<message::Vote>);
_8 = <std::option::Option<Vote> as Clone>::clone(move _9) -> [return: bb3, unwind continue];"""),
        3: (False, """_11 = &(*_1);
_10 = {closure@crates/iroha_sumeragi/src/machine/votes.rs:507:25: 507:28} { self: move _11 };
_7 = std::option::Option::<Vote>::filter::<{closure@crates/iroha_sumeragi/src/machine/votes.rs:507:25: 507:28}>(move _8, move _10) -> [return: bb4, unwind continue];"""),
        4: (False, """_13 = &(((*_1).40: machine::Mine).2: std::option::Option<message::Vote>);
_12 = <std::option::Option<Vote> as Clone>::clone(move _13) -> [return: bb5, unwind: bb31];"""),
        5: (False, """_46 = const true;
_6 = [move _7, move _12];
_15 = &((*_1).65: pacemaker::Pacemaker);
_16 = copy ((*_1).21: u64);
_14 = Pacemaker::t_retx(move _15, move _16) -> [return: bb6, unwind: bb34];"""),
        6: (False, """_18 = copy (((*_1).2: api::LocalParams).4: u64);
_17 = retransmit_spacing(const 1_u32, copy _14, move _18) -> [return: bb7, unwind: bb34];"""),
        7: (False, """_46 = const false;
_22 = move _6;
_21 = <[std::option::Option<Vote>; 2] as IntoIterator>::into_iter(move _22) -> [return: bb8, unwind: bb34];"""),
        8: (False, """_20 = <std::array::IntoIter<std::option::Option<Vote>, 2> as Iterator>::enumerate(move _21) -> [return: bb9, unwind: bb34];"""),
        9: (False, """_19 = <Enumerate<std::array::IntoIter<std::option::Option<Vote>, 2>> as IntoIterator>::into_iter(move _20) -> [return: bb10, unwind: bb34];"""),
        10: (False, """_23 = move _19;
goto -> bb11;"""),
        11: (False, """_25 = &mut _23;
_24 = <Enumerate<std::array::IntoIter<std::option::Option<Vote>, 2>> as Iterator>::next(copy _25) -> [return: bb12, unwind: bb30];"""),
        12: (False, """_26 = discriminant(_24);
switchInt(move _26) -> [0: bb15, 1: bb14, otherwise: bb13];"""),
        13: (False, """unreachable;"""),
        14: (False, """_27 = copy (((_24 as Some).0: (usize, std::option::Option<message::Vote>)).0: usize);
_28 = move (((_24 as Some).0: (usize, std::option::Option<message::Vote>)).1: std::option::Option<message::Vote>);
_30 = discriminant(_28);
switchInt(move _30) -> [1: bb16, 0: bb11, otherwise: bb13];"""),
        15: (False, """drop(_23) -> [return: bb23, unwind: bb34];"""),
        16: (False, """_29 = move ((_28 as Some).0: message::Vote);
_32 = &_29;
_31 = votes::<impl Core>::route(copy _1, copy _32) -> [return: bb17, unwind: bb29];"""),
        17: (False, """_36 = &mut ((*_1).41: [std::option::Option<machine::Retx>; 2]);
_35 = move _36 as &mut [std::option::Option<machine::Retx>] (PointerCoercion(Unsize, Implicit));
_34 = core::slice::<impl [std::option::Option<Retx>]>::get_mut::<usize>(move _35, copy _27) -> [return: bb18, unwind: bb29];"""),
        18: (False, """_33 = std::option::Option::<&mut std::option::Option<Retx>>::and_then::<&mut Retx, for<'a> fn(&'a mut std::option::Option<Retx>) -> std::option::Option<&'a mut Retx> {std::option::Option::<Retx>::as_mut}>(move _34, std::option::Option::<Retx>::as_mut) -> [return: bb19, unwind: bb29];"""),
        19: (False, """_37 = discriminant(_33);
switchInt(move _37) -> [1: bb20, 0: bb22, otherwise: bb13];"""),
        20: (False, """_38 = move ((_33 as Some).0: &mut machine::Retx);
_40 = copy ((*_1).12: u64);
_39 = core::num::<impl u64>::saturating_add(move _40, copy _17) -> [return: bb21, unwind: bb29];"""),
        21: (False, """((*_38).0: u64) = move _39;
((*_38).1: u32) = const 1_u32;
goto -> bb22;"""),
        22: (False, """drop(_29) -> [return: bb11, unwind: bb30];"""),
        23: (False, """_41 = copy ((*_1).20: u64);
_42 = proposal::<impl Core>::try_prepare(copy _1) -> [return: bb24, unwind: bb34];"""),
        24: (False, """_44 = &(*_1);
_43 = Core::same_height(move _44, copy _41) -> [return: bb25, unwind: bb34];"""),
        25: (False, """switchInt(move _43) -> [0: bb27, otherwise: bb26];"""),
        26: (False, """_45 = votes::<impl Core>::try_commit(copy _1) -> [return: bb35, unwind: bb34];"""),
        27: (False, """_46 = const false;
goto -> bb28;"""),
        28: (False, """return;"""),
        29: (True, """drop(_29) -> [return: bb30, unwind terminate(cleanup)];"""),
        30: (True, """drop(_23) -> [return: bb34, unwind terminate(cleanup)];"""),
        31: (True, """drop(_7) -> [return: bb32, unwind terminate(cleanup)];"""),
        32: (True, """resume;"""),
        33: (True, """drop(_6) -> [return: bb32, unwind terminate(cleanup)];"""),
        34: (True, """switchInt(copy _46) -> [0: bb32, otherwise: bb33];"""),
        35: (False, """goto -> bb27;"""),
    },
    'on_vote::{closure#0}': {
        0: (False, """_3 = copy ((*_2).4: u64);
_5 = no_retag copy (_1.0: &u64);
_4 = copy (*_5);
_0 = Eq(move _3, move _4);
return;"""),
    },
    'on_vote::{closure#1}': {
        0: (False, """_3 = no_retag copy (_1.0: &message::Vote);
_0 = same_value(copy _2, copy _3) -> [return: bb1, unwind continue];"""),
        1: (False, """return;"""),
    },
    'try_form_qc::{closure#0}': {
        0: (False, """_3 = copy ((*_2).4: u64);
_5 = no_retag copy (_1.0: &message::Vote);
_4 = copy ((*_5).4: u64);
_0 = Ge(move _3, move _4);
return;"""),
    },
    'raise_stage::{closure#0}': {
        0: (False, """_4 = no_retag copy (_1.0: &machine::Core);
_3 = Core::has_pqc_of_view(copy _4) -> [return: bb1, unwind continue];"""),
        1: (False, """_0 = Not(move _3);
return;"""),
    },
    'on_vote::promoted[0]': {
        0: (False, """_1 = VoteKind::Prepare;
_0 = &_1;
return;"""),
    },
    'try_form_qc::promoted[0]': {
        0: (False, """_1 = VoteKind::Prepare;
_0 = &_1;
return;"""),
    },
}


# Pool rows use the extensional Option-at-slot abstraction of VotePool.Pool.
# The map's absence and an all-empty row have identical observations. Existing
# Rust rows all have the uniform length fixed by the Pools constructor.
class _CollectionBody:
    """Parse the entire CFG including cleanup edges. Symbolic reads consume full blocks."""

    def __init__(self, mir, name, signature, source=None):
        owner = (r"[\w:]*<impl at " + re.escape(source) + r":\d+:\d+: \d+:\d+>::"
                 if source else "")
        pattern = r"^fn " + owner + re.escape(name) + re.escape(signature) + r" \{$"
        hits = header_matches(mir, pattern)
        if len(hits) != 1:
            raise Unsupported("collection MIR signature: " + name)
        end = mir.find("\n}", hits[0].end())
        if end == -1:
            raise Unsupported("missing collection method body: " + name)
        graph = caller_blocks(mir[hits[0].start():end+2])
        self.blocks = {f"bb{i}": ops for i, (_, ops) in graph.items()}
        self.clean = {f"bb{i}" for i, (cleanup, _) in graph.items() if cleanup}
        self.seen = set()

    def finish(self):
        if self.seen != self.blocks.keys():
            raise Unsupported("uninterpreted collection blocks: " + str(self.blocks.keys() - self.seen))


def _check_insert_drops(body):
    """Validate the owned Vote's normal and unwind paths before symbolic execution.

    The incoming vote is live up to its move in bb6. Both exits of the
    overwritten slot's destructor install the same new value. Cleanup of
    the remaining vote never changes the pool.
    """
    glue = {
        "bb6": [
            "_17 = move ((_12 as Some).0: &mut std::option::Option<message::Vote>);",
            "_20 = const false;",
            "_19 = move _2;",
            "_18 = std::option::Option::<Vote>::Some(move _19);",
            "drop((*_17)) -> [return: bb7, unwind: bb8];",
        ],
        "bb7": ["(*_17) = move _18;", "goto -> bb9;"],
        "bb8": ["(*_17) = move _18;", "goto -> bb14;"],
        "bb9": ["switchInt(copy _20) -> [0: bb10, otherwise: bb12];"],
        "bb10": ["return;"],
        "bb11": ["resume;"],
        "bb12": ["drop(_2) -> [return: bb10, unwind continue];"],
        "bb13": ["drop(_2) -> [return: bb11, unwind terminate(cleanup)];"],
        "bb14": ["switchInt(copy _20) -> [0: bb11, otherwise: bb13];"],
        "bb15": ["unreachable;"],
    }
    blocks = body.blocks
    if (blocks.keys() != {f"bb{i}" for i in range(16)}
            or body.clean != {"bb8", "bb11", "bb13", "bb14"}
            or blocks["bb0"][:2] != ["_20 = const false;", "_20 = const true;"]
            or blocks["bb5"] != ["_16 = discriminant(_12);",
                                 "switchInt(move _16) -> [1: bb6, 0: bb9, otherwise: bb15];"]
            or any(blocks[k] != v for k, v in glue.items())):
        raise Unsupported("unexpected vote replacement or destructor path")
    blocks["bb0"] = blocks["bb0"][2:]
    for i in range(5):
        ops = blocks[f"bb{i}"]
        suffix = f" -> [return: bb{i + 1}, unwind: bb14];"
        if (not ops or not ops[-1].endswith(suffix)
                or any(re.search(r"\b_20\b|\bmove _2\b", op) for op in ops)):
            raise Unsupported("unexpected insert ownership or unwind edge")
        ops[-1] = ops[-1].removesuffix(suffix) + f" -> [return: bb{i + 1}, unwind continue];"
    # Keep the store, value and branch in the interpreter. The destructor
    # and the conditional drop have no further writes on normal return.
    blocks["bb6"] = [glue["bb6"][0], *glue["bb6"][2:4], "goto -> bb7;"]
    blocks["bb9"] = ["goto -> bb10;"]
    body.seen.update({"bb8", "bb11", "bb12", "bb13", "bb14"})


def _collection_closure(mir, name):
    location = r"\{closure@crates/iroha_sumeragi/src/machine/votes.rs:\d+:\d+: \d+:\d+\}"
    pattern = (r"^fn votes::<impl at crates/iroha_sumeragi/src/machine/votes.rs:\d+:\d+: \d+:\d+>::"
               + re.escape(name) + r"\(_1: (?:&mut )?(" + location + r")")
    hits = header_matches(mir, pattern)
    if len(hits) != 1:
        raise Unsupported("ambiguous collection closure: " + name)
    return hits[0][1]


def _collection_programs(mir):
    src = "crates/iroha_sumeragi/src/machine/votes.rs"
    vec = "std::vec::Vec"
    opt = "std::option::Option"
    row = f"{vec}<{opt}<Vote>>"
    table = f"BTreeMap::<(u64, VoteKind), {row}>"
    table_long = ("std::collections::BTreeMap<(u64, message::VoteKind), "
                  "std::vec::Vec<std::option::Option<message::Vote>>>")
    flatten = f"std::iter::Flatten<std::slice::Iter<'_, {opt}<Vote>>>"
    votes = "std::vec::Vec<&Vote>"
    closure_names = ("get::{closure#0}", "insert::{closure#0}", "matching::{closure#0}",
                     "matching::{closure#0}::{closure#0}", "signers_in_view::{closure#0}")
    # Preserve the exact caller of the whole-MIR index on Python 3.11,
    # where a dictionary comprehension would contribute an extra frame.
    closures = {}
    for name in closure_names:
        closures[name] = _collection_closure(mir, name)
    getc, emptyc, groupc, matchc, flagc = closures.values()
    vf = fields(mir, "Vote")
    pf = fields(mir, "Pools")
    vfmap = {f"{vf[field]}: {typ}": prop for field, typ, prop in [
        ("kind", "message::VoteKind", "fields.kind"), ("view", "u64", "fields.view"),
        ("signer", "u32", "signer"), ("block_hash", "types::Hash32", "fields.value.blockHash"),
        ("result", "types::Hash32", "fields.value.result")]}
    ident = lambda a: a
    # Calls are dispatched by their full type-instantiated ABI. The result of
    # each call is an expression in its actual operands, including closures.
    calls = {
        "<usize as TryFrom<u32>>::try_from": lambda i: ("ok", i),
        f"std::result::Result::<usize, TryFromIntError>::unwrap_or":
            lambda result, default: require(result, "ok", 1)[0] if default == "usizeMax" else bad(default),
        "usize_of": lambda i: apply("index", i),
        "Vote::value": lambda x: apply("value", x),
        "<(Hash32, Hash32) as PartialEq>::eq": lambda a, b: ("eq", a, b),
        "same_value": lambda a, b: apply("same", a, b),
        f"{table}::get::<(u64, VoteKind)>": lambda p, key: ("row", p, *require(key, "pair", 2)),
        f"{table}::entry": lambda p, key: ("entry", p, *require(key, "pair", 2)),
        f"std::collections::btree_map::Entry::<'_, (u64, VoteKind), {row}>::or_insert_with::<{emptyc}>":
            lambda entry, f: ("slots", *require(entry, "entry", 3),
                              fill(closure(f, emptyc, "n"))),
        f"{opt}::<&{row}>::and_then::<&{opt}<Vote>, {getc}>":
            lambda r, f: access(r, closure(f, getc, "signer")),
        f"{opt}::<&{opt}<Vote>>::and_then::<&Vote, for<'a> fn(&'a {opt}<Vote>) -> {opt}<&'a Vote> "
            f"{{{opt}::<Vote>::as_ref}}>": lambda x, f: require(x, "cell", 1)[0]
            if f == "asRef" else bad(f),
        f"{opt}::<&{row}>::map::<{votes}, {groupc}>":
            lambda r, f: ("maybeList", group(r, closure(f, groupc, "x"))),
        f"{opt}::<{votes}>::unwrap_or_default": lambda x: require(x, "maybeList", 1)[0],
        f"<{row} as Deref>::deref": ident, f"<{row} as DerefMut>::deref_mut": ident,
        f"core::slice::<impl [{opt}<Vote>]>::get::<usize>":
            lambda r, i: ("cell", ("get", *require(r, "row", 3), i)),
        f"core::slice::<impl [{opt}<Vote>]>::get_mut::<usize>":
            lambda r, i: ("place", *require(r, "slots", 4), i),
        f"core::slice::<impl [{opt}<Vote>]>::iter": lambda r: ("rowIter", *require(r, "row", 3)),
        f"<std::slice::Iter<'_, {opt}<Vote>> as Iterator>::flatten":
            lambda it: ("inRow", *require(it, "rowIter", 3)),
        f"<{flatten} as Iterator>::filter::<{matchc}>":
            lambda it, f: ("filtered", *require(it, "inRow", 3),
                           predicate("v", closure(f, matchc, "x"))),
        f"<Filter<{flatten}, {matchc}> as Iterator>::collect::<{votes}>": ident,
        f"std::vec::from_elem::<{opt}<Vote>>":
            lambda elem, size: ("size", size) if elem == "none" else bad(elem),
    }

    def bad(value):
        raise Unsupported("unsupported collection expression: " + str(value))

    def require(x, op, arity):
        if not isinstance(x, tuple) or len(x) != arity + 1 or x[0] != op:
            return bad(x)
        return x[1:]

    def closure(x, loc, field):
        key, name, value = require(x, "closure", 3)
        if (key, name) != (loc, field):
            return bad(x)
        return value

    def render(t):
        if isinstance(t, str):
            return t
        head, *args = t
        args = [render(v) for v in args]
        if head == "prop":
            return f"{args[0]}.{args[1]}"
        if head == "eq":
            return f"({args[0]} == {args[1]})"
        if head == "pair":
            return f"({args[0]}, {args[1]})"
        if head == "get":
            p, w, k, i = args
            return f"{p} {k} {w} {i}"
        if head == "filtered":
            p, w, k, test = args
            return f"((List.range n).filterMap ({p} {k} {w})).filter (fun v => {test})"
        if head == "put":
            p, w, k, n, i, vote = args
            return (f"fun a b j => if {i} < {n} ∧ a = {k} ∧ b = {w} ∧ j = {i} "
                    f"then some {vote} else {p} a b j")
        return bad(t)

    def operand(raw, regs):
        if raw == "const core::num::<impl usize>::MAX":
            return "usizeMax"
        if raw == f"{opt}::<Vote>::as_ref":
            return "asRef"
        if raw == f"{opt}::<Vote>::None":
            return "none"
        if raw in ("VoteKind::Prepare", "VoteKind::Commit"):
            return "." + raw.split("::")[-1].lower()
        for pattern in (r"(?:copy |move |&mut |&)(_\d+)", r"(?:no_retag )?copy \(\*(_\d+)\)"):
            match = re.fullmatch(pattern, raw)
            if match:
                return regs[match[1]]
        match = re.fullmatch(r"(?:copy |&mut |&)\(\(?\*?(_\d+)\)?\.(\d+: .+)\)", raw)
        if match:
            target, field = regs[match[1]], match[2]
            if target == "p" and field == f"{pf['slots']}: {table_long}":
                return target
            if target == "p" and field == f"{pf['n']}: usize":
                return "n"
            if field in vfmap:
                return ("prop", target, vfmap[field])
        match = re.fullmatch(r"no_retag copy \(\(?\*?(_\d+)\)?\.0: &(?:u32|usize|message::Vote)\)", raw)
        if match:
            return require(regs[match[1]], "capture", 1)[0]
        match = re.fullmatch(r"(\{closure@[^}]+\}) \{ (x|signer|n): (.+) \}", raw)
        if match and match[1] in closures.values():
            return ("closure", match[1], match[2], operand(match[3], regs))
        match = re.fullmatch(r"\(([^,]+), ([^,]+)\)", raw)
        if match:
            return ("pair", operand(match[1], regs), operand(match[2], regs))
        match = re.fullmatch(r"discriminant\((_\d+)\)", raw)
        if match:
            return ("tag", regs[match[1]])
        match = re.fullmatch(r"move \(\((_\d+) as Some\)\.0: &mut std::option::Option<message::Vote>\)", raw)
        if match:
            return ("target", *require(regs[match[1]], "place", 5))
        match = re.fullmatch(r"std::option::Option::<Vote>::Some\((.+)\)", raw)
        if match:
            return ("some", operand(match[1], regs))
        return bad(raw)

    def execute(name, sig, args, srcpath=src):
        body = _CollectionBody(mir, name, sig, srcpath)
        if name == "insert":
            _check_insert_drops(body)

        def walk(block, regs, store=None, stack=()):
            if block in stack or block in body.clean or block not in body.blocks:
                return bad(block)
            body.seen.add(block)
            path = (*stack, block)
            lines = body.blocks[block]
            for line in lines[:-1]:
                m = re.fullmatch(r"(_\d+) = (.+);", line)
                if m:
                    regs[m[1]] = operand(m[2], regs)
                    continue
                m = re.fullmatch(r"\(\*(_\d+)\) = (.+);", line)
                if m and store is None:
                    dest = require(regs[m[1]], "target", 5)
                    value, = require(operand(m[2], regs), "some", 1)
                    store = ("write", *dest, value)
                    continue
                return bad(line)
            end = lines[-1]
            if end == "return;":
                return store if store else regs.get("_0", "unit")
            goto = re.fullmatch(r"goto -> (bb\d+);", end)
            if goto:
                return walk(goto[1], regs, store, path)
            call = re.fullmatch(r"(_\d+) = (.+)\(([^()]*)\) -> \[return: (bb\d+), unwind continue\];", end)
            if call and call[2] in calls:
                operands = [operand(a, regs) for a in call[3].split(", ")]
                regs[call[1]] = calls[call[2]](*operands)
                return walk(call[4], regs, store, path)
            branch = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[1: (bb\d+), 0: (bb\d+), otherwise: (bb\d+)\];", end)
            if branch and not store:
                place, = require(regs[branch[1]], "tag", 1)
                dest = require(place, "place", 5)
                if body.blocks.get(branch[4]) != ["unreachable;"]:
                    return bad(end)
                body.seen.add(branch[4])
                some = walk(branch[2], dict(regs), stack=path)
                none = walk(branch[3], dict(regs), stack=path)
                if none != "unit" or require(some, "write", 6)[:5] != dest:
                    return bad((some, none))
                return ("put", *dest, some[-1])
            return bad(end)
        try:
            out = walk("bb0", {f"_{i}": a for i, a in enumerate(args, 1)})
            body.finish()
            return out
        except (KeyError, TypeError, IndexError) as error:
            raise Unsupported("unbound or ill-typed collection operand in " + name) from error

    methods = {
        "index": ("usize_of", "(_1: u32) -> usize", None),
        "value": ("value", "(_1: &Vote) -> (Hash32, Hash32)", "crates/iroha_sumeragi/src/message.rs"),
        "same": ("same_value", "(_1: &Vote, _2: &Vote) -> bool", None),
    }

    def apply(name, *args):
        method_name, sig, path = methods[name]
        return execute(method_name, sig, args, path)

    def access(r, i):
        return execute(closure_names[0], f"(_1: {getc}, _2: &{row}) -> {opt}<&{opt}<Vote>>",
                       [("capture", i), r])

    def fill(n):
        return require(execute(closure_names[1], f"(_1: {emptyc}) -> {row}", [("capture", n)]), "size", 1)[0]

    def group(r, x):
        return execute(closure_names[2], f"(_1: {groupc}, _2: &{row}) -> {votes}", [("capture", x), r])

    def predicate(a, b):
        return execute(closure_names[3], f"(_1: &mut {matchc}, _2: &&Vote) -> bool", [("capture", b), a])

    same = render(apply("same", "a", "b"))
    get = render(execute("get", f"(_1: &Pools, _2: VoteKind, _3: u64, _4: u32) -> {opt}<&Vote>",
                         ["p", "k", "w", "i"]))
    put = render(execute("insert", "(_1: &mut Pools, _2: Vote) -> ()", ["p", "x"]))
    matching = render(execute("matching", f"(_1: &Pools, _2: &Vote) -> {votes}", ["p", "x"]))
    flag = execute(closure_names[4], f"(_1: &mut {flagc}, _2: &bool) -> bool", [("capture", ()), "flag"])
    return same, get, put, matching, flag, flagc, vf, pf, table_long


def _collection_signers(mir, flag, flagc, vf, pf, table_long):
    """Lower the two nested iterator loops to a per-bit existential scan.

    A false bit is initialized for every i<n. All permitted writes set a bit
    to true. Consequently each final bit is the disjunction of the writes to
    that index. The order of the two rows and their entries is immaterial for
    this projection. Track the actual operands, RHSs and both loop backedges.
    """
    body = _CollectionBody(mir, "signers_in_view",
                           "(_1: &Pools, _2: u64, _3: std::option::Option<u32>) -> usize",
                           "crates/iroha_sumeragi/src/machine/votes.rs")
    vec = "std::vec::Vec"
    opt = "std::option::Option"
    row = f"{vec}<{opt}<Vote>>"
    map_get = f"BTreeMap::<(u64, VoteKind), {row}>::get::<(u64, VoteKind)>"
    inner = f"std::option::IntoIter<&{row}>"
    outer = "std::array::IntoIter<VoteKind, 2>"
    bit = "std::vec::IntoIter<bool>"
    vars_ = {"poolArg": "_1", "viewArg": "_2", "mineArg": "_3", "ret": "_0"}

    def register(name, value):
        if name in vars_ and vars_[name] != value:
            raise Unsupported("unstable collection binding: " + name)
        if value.startswith("_") and value in vars_.values() and vars_.get(name) != value:
            raise Unsupported("aliased collection loop local: " + name)
        vars_[name] = value

    def pattern(source):
        # Identifiers introduced with $name must be MIR locals; each later
        # occurrence denotes that same binding. A ?name captures a block edge.
        seen_in_line = set()
        parts = []
        for token in re.split(r"(\$[A-Za-z]+|\?[A-Za-z]+|%[A-Za-z]+)", source):
            if token.startswith(("$", "?", "%")) and re.fullmatch(r"[?$%][A-Za-z]+", token):
                name = token[1:]
                if name in vars_:
                    parts.append(re.escape(vars_[name]))
                elif name in seen_in_line:
                    parts.append("(?P=" + name + ")")
                else:
                    values = {"$": r"_\d+", "?": r"bb\d+", "%": r"(?:Prepare|Commit|eq|ne)"}
                    parts.append("(?P<" + name + ">" + values[token[0]] + ")")
                    seen_in_line.add(name)
            else:
                parts.append(re.escape(token))
        return "".join(parts)

    def interpret(label, *syntax, clean=False):
        bb = vars_.get(label, label)
        if bb in body.seen or bb not in body.blocks or (bb in body.clean) != clean:
            raise Unsupported("undecoded collection loop edge: " + bb)
        body.seen.add(bb)
        code = body.blocks[bb]
        if len(code) != len(syntax):
            raise Unsupported("unexpected instructions in collection " + label)
        for instruction, spec in zip(code, syntax, strict=True):
            m = re.fullmatch(pattern(spec), instruction)
            if not m:
                raise Unsupported(f"unsupported {label} instruction: {instruction}")
            for name, value in m.groupdict().items():
                register(name, value)

    def call(result, symbol, argv, to, unwind="cleanupOuter"):
        edge = "unwind continue" if unwind is None else "unwind: ?" + unwind
        return f"${result} = {symbol}({argv}) -> [return: ?{to}, {edge}];"

    def goto(to):
        return f"goto -> ?{to};"

    interpret("bb0", "$dropFlag = const false;", f"$n = copy ((*_1).{pf['n']}: usize);",
              "$dropFlag = const true;", call("seen", "std::vec::from_elem::<bool>",
                                              "const false, move $n", "kinds", None))
    interpret("kinds", "$k = VoteKind::%firstKind;", "$l = VoteKind::%secondKind;",
              "$two = [move $k, move $l];",
              call("rawKinds", "<[VoteKind; 2] as IntoIterator>::into_iter", "move $two", "beginKinds", "dropSeen"))
    interpret("beginKinds", "$kindsIt = move $rawKinds;", goto("nextKind"))
    interpret("nextKind", "$kindRef = &mut $kindsIt;",
              call("kindOpt", f"<{outer} as Iterator>::next", "copy $kindRef", "branchKind"))
    interpret("branchKind", "$kindTag = discriminant($kindOpt);",
              "switchInt(move $kindTag) -> [0: ?endKinds, 1: ?readRow, otherwise: ?impossible];")
    interpret("impossible", "unreachable;")
    interpret("readRow", "$kind = copy (($kindOpt as Some).0: message::VoteKind);",
              f"$map = &((*_1).{pf['slots']}: {table_long});", "$key = (copy _2, copy $kind);",
              "$keyRef = &$key;", call("rowOpt", map_get, "move $map, copy $keyRef", "iterRow"))
    interpret("iterRow", call("rowsIt", f"<{opt}<&{row}> as IntoIterator>::into_iter", "move $rowOpt", "flatRows"))
    interpret("flatRows", call("slotsIt", f"<{inner} as Iterator>::flatten", "move $rowsIt", "flatSlots"))
    interpret("flatSlots", call("votesIt", f"<std::iter::Flatten<{inner}> as Iterator>::flatten", "move $slotsIt", "iterVotes"))
    interpret("iterVotes", call("rawVotes", f"<std::iter::Flatten<std::iter::Flatten<{inner}>> as IntoIterator>::into_iter",
                                "move $votesIt", "beginVotes"))
    interpret("beginVotes", "$votes = move $rawVotes;", goto("nextVote"))
    interpret("nextVote", "$votesRef = &mut $votes;",
              call("voteOpt", f"<std::iter::Flatten<std::iter::Flatten<{inner}>> as Iterator>::next", "copy $votesRef", "branchVote"))
    interpret("branchVote", "$voteTag = discriminant($voteOpt);",
              "switchInt(move $voteTag) -> [0: ?nextKind, 1: ?guard, otherwise: ?impossible];")
    interpret("guard", "$vote = copy (($voteOpt as Some).0: &message::Vote);",
              f"$signer = copy ((*$vote).{vf['signer']}: u32);",
              "$some = std::option::Option::<u32>::Some(move $signer);", "$someRef = &$some;", "$ex = &_3;",
              call("keep", "<std::option::Option<u32> as PartialEq>::%op", "move $someRef, move $ex", "guardBranch"))
    interpret("guardBranch", "switchInt(move $keep) -> [0: ?nextVote, otherwise: ?locate];")
    interpret("locate", "$seenRef = &mut $seen;",
              call("array", f"<{vec}<bool> as DerefMut>::deref_mut", "move $seenRef", "index"))
    interpret("index", f"$idx = copy ((*$vote).{vf['signer']}: u32);",
              call("natIdx", "usize_of", "move $idx", "lookup"))
    interpret("lookup", call("slot", "core::slice::<impl [bool]>::get_mut::<usize>", "copy $array, move $natIdx", "inRange"))
    interpret("inRange", "$slotTag = discriminant($slot);",
              "switchInt(move $slotTag) -> [1: ?setBit, 0: ?nextVote, otherwise: ?impossible];")
    interpret("setBit", "$bitRef = move (($slot as Some).0: &mut bool);", "(*$bitRef) = const true;", goto("nextVote"))
    interpret("endKinds", "drop($kindsIt) -> [return: ?iterSeen, unwind: ?dropSeen];")
    interpret("iterSeen", "$dropFlag = const false;", "$bits = move $seen;",
              call("bitsIt", f"<{vec}<bool> as IntoIterator>::into_iter", "move $bits", "filterSeen", "dropSeen"))
    interpret("filterSeen", call("filtered", f"<{bit} as Iterator>::filter::<{flagc}>",
                                 f"move $bitsIt, const ZeroSized: {flagc}", "count", "dropSeen"))
    register("ret", "_0")
    interpret("count", call("ret", f"<Filter<{bit}, {flagc}> as Iterator>::count", "move $filtered", "done", "dropSeen"))
    interpret("done", "$dropFlag = const false;", "return;")
    interpret("cleanupOuter", "drop($kindsIt) -> [return: ?dropSeen, unwind terminate(cleanup)];", clean=True)
    interpret("dropSeen", "switchInt(copy $dropFlag) -> [0: ?resume, otherwise: ?dropBits];", clean=True)
    interpret("dropBits", "drop($seen) -> [return: ?resume, unwind terminate(cleanup)];", clean=True)
    interpret("resume", "resume;", clean=True)
    body.finish()
    if flag != "flag" or vars_["op"] not in {"eq", "ne"}:
        raise Unsupported("unsupported final bit predicate or signer guard")
    op = "==" if vars_["op"] == "eq" else "!="
    kinds = [vars_[name].lower() for name in ("firstKind", "secondKind")]
    return (f"  let occupied (k : VotePool.Kind) (i : Nat) :=\n"
            f"    ((List.range n).filterMap (p k w)).any (fun v => v.signer == i)\n"
            f"  (List.range n).countP (fun i => some i {op} mine && "
            f"(occupied .{kinds[0]} i || occupied .{kinds[1]} i))")


def collection_program(mir):
    same, get, put, matching, flag, flagc, vf, pf, table_long = _collection_programs(mir)
    signers = _collection_signers(mir, flag, flagc, vf, pf, table_long)
    return (f"def poolSameValue (a b : VotePool.Vote) : Bool := {same}\n\n"
            f"def poolGet (p : VotePool.Pool) (k : VotePool.Kind) (w : UInt64) (i : Nat) := {get}\n\n"
            f"def poolPut (n : Nat) (p : VotePool.Pool) (x : VotePool.Vote) : VotePool.Pool :=\n  {put}\n\n"
            f"def poolMatching (n : Nat) (p : VotePool.Pool) (x : VotePool.Vote) :=\n  {matching}\n\n"
            f"def poolSignersInView (n : Nat) (p : VotePool.Pool) (w : UInt64) (mine : Option Nat) :=\n{signers}\n")


# The crypto subgraph has a fixed Result/iterator/drop scaffold. Match its
# edges and typed operands exactly. Recover variable vote projections from the
# constructor, including the signed fields, sort key and aggregate inputs.
_CRYPTO_DIR = "crates/iroha_sumeragi/src/"
_CRYPTO_ITEMS = {
    "form": ("", "form_qc", "_1: &dyn crypto::Crypto, _2: usize, _3: &[&Vote]", "std::result::Result<Qc, FormError>"),
    "aggregate": ("", "aggregate_certificate", "_1: &dyn crypto::Crypto, _2: &[IndividualWire]", "std::result::Result<AggregateWire, FormError>"),
    "reject": ("", "reject_if", "_1: bool, _2: E", "std::result::Result<(), E>"),
    "key": ("crypto.rs", "key", "_1: &Verifier<'_>, _2: &Hash32, _3: &EpochId, _4: u32", "std::result::Result<&types::PublicKey, CertError>"),
    "verify": ("crypto.rs", "verify_vote", "_1: &Verifier<'_>, _2: &Vote", "std::result::Result<(), CertError>"),
    "preimage": ("message.rs", "preimage", "_1: &Vote", "std::vec::Vec<u8>"),
    "member": ("types.rs", "get", "_1: &Committee, _2: u32", "std::option::Option<&types::PublicKey>"),
}
_VOTE_PATHS = {
    "kind": ("message::VoteKind", "fields.kind"), "instance": ("types::Hash32", "fields.instanceId"),
    "epoch": ("types::EpochId", "fields.epoch"), "height": ("u64", "fields.height"),
    "view": ("u64", "fields.view"), "block_hash": ("types::Hash32", "fields.value.blockHash"),
    "result": ("types::Hash32", "fields.value.result"), "signer": ("u32", "signer"),
    "sig": ("types::signatures::IndividualWire", "sig"),
}


def _crypto_item(mir, owner, name, args, result):
    path = _CRYPTO_DIR + owner
    header = (r"[\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::") if owner else ""
    matches = header_matches(mir, "^fn " + header + re.escape(name) + r"\(" + args
                             + r"\) -> " + re.escape(result) + r" \{$")
    if len(matches) != 1:
        raise Unsupported(f"expected one typed pool crypto item: {name}")
    hit = matches[0]
    end = mir.find("\n}", hit.end())
    if end < 0:
        raise Unsupported(f"unfinished pool crypto item: {name}")
    return mir[hit.start():end + 2], hit


def _crypto_shape(raw, aliases, selected, layout):
    """Keep all edges, including unwinding. Abstract only typed reads the emitter consumes."""
    reads = {}
    text = raw.splitlines()
    body = []
    block = None
    block_keys = set()
    started = False
    for line in text[1:-1]:
        header = re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", line)
        if header:
            if block is not None or header[1] in block_keys:
                raise Unsupported("duplicate or nested crypto block")
            block = int(header[1])
            block_keys.add(header[1])
            body.append(f"{block}{'!' if header[2] else ''}")
            started = True
            continue
        if block is None:
            if not line or (not started and re.fullmatch(
                r"\s*(?:debug .+;|let (?:mut )?_\d+: .+;|scope \d+ \{|\})", line
            )):
                continue
            raise Unsupported(f"unexpected crypto MIR outside block: {line}")
        if line == "    }":
            block = None
            continue
        if re.fullmatch(r"        Storage(?:Live|Dead)\(_\d+\);", line):
            continue
        if not re.fullmatch(r"        \S.*;", line):
            raise Unsupported(f"unexpected crypto MIR: {line}")
        op = line.strip()
        load = re.fullmatch(r"(_\d+) = (&|copy )\(\(\*(_\d+)\)\.(\d+): ([^)]+)\);", op)
        if load and (block, load[1]) in selected:
            field = layout.get(int(load[4]))
            if field not in _VOTE_PATHS or _VOTE_PATHS[field][0] != load[5]:
                raise Unsupported(f"invalid vote projection: {op}")
            key = (block, load[1])
            if key in reads:
                raise Unsupported(f"duplicate vote projection: {op}")
            reads[key] = field
            op = f"{load[1]} = {load[2]}(({load[3]}).@vote:{load[5]});"
        if selected == _FORM_READS and block in (7, 10):
            compare = re.fullmatch(r"(_\d+) = (Lt|Gt|Le|Ge|Eq|Ne)\((move _\d+), (copy _\d+)\);", op)
            if compare:
                key = (block, "cmp")
                if key in reads:
                    raise Unsupported("duplicate quorum comparison")
                reads[key] = compare[2]
                op = f"{compare[1]} = @cmp({compare[3]}, {compare[4]});"
        for source, short in aliases:
            op = op.replace(source, short)
        body[-1] += " " + op
    if block is not None or not selected <= reads.keys():
        raise Unsupported("incomplete pool crypto body or projection")
    return "\n".join(body), reads


# These locations name register definitions, not the value projected there.
# The scaffold separately checks their sources, uses and successors.
_FORM_COMPARE = [(26, 43, 44), (29, 46, 47), (31, 49, 50), (33, 52, 53),
                 (34, 55, 56), (35, 58, 59), (38, 60, 61)]
_FORM_READS = {(bb, f"_{reg}") for bb, a, b in _FORM_COMPARE for reg in (a, b)} | {
    (42, "_70"), (45, "_73"), *((57, f"_{i}") for i in range(85, 92))}
_CRYPTO_READS = {
    "form": _FORM_READS, "preimage": {(0, f"_{i}") for i in range(2, 9)},
    "verify": {(0, "_5"), (0, "_6"), (0, "_7"), (7, "_16")},
    "sort": {(0, "_0")}, "signature": {(0, "_3")},
}


def _crypto_shapes(mir):
    layout = {i: f for f, i in fields(mir, "Vote").items()}
    aliases = {}
    items = {}
    for key, (owner, name, args, result) in _CRYPTO_ITEMS.items():
        items[key], _ = _crypto_item(mir, owner, name, re.escape(args), result)
    for i, (key, result) in enumerate((("sort", "u32"), ("signature", "IndividualWire"))):
        closure = r"(\{closure@crates/iroha_sumeragi/src/crypto.rs:\d+:\d+: \d+:\d+\})"
        items[key], match = _crypto_item(mir, "", f"form_qc::{{closure#{i}}}",
                                        "_1: &mut " + closure + ", _2: &&Vote", result)
        if match[1] in aliases:
            raise Unsupported("aliased sort and signature closures")
        aliases[match[1]] = "@" + key
    verifier = fields(mir, "Verifier::<'_>")
    for index, field in enumerate(("crypto", "instance", "epoch", "committee")):
        if verifier.get(field) != index:
            raise Unsupported("changed verifier field layout")
    if fields(mir, "Committee").get("members") != 0:
        raise Unsupported("changed committee lookup")
    aliases.update(_CRYPTO_ALIASES)
    expansions = sorted(aliases.items(), key=lambda item: -len(item[0]))
    return {key: _crypto_shape(raw, expansions, _CRYPTO_READS.get(key, set()), layout)
            for key, raw in items.items()}


# Only spelling abbreviations. The operand lists and edge destinations remain
# in the scaffold so an unconsumed instruction, unknown callee, changed data
# dependency or new basic block fails the regeneration gate.
_CRYPTO_ALIASES = {
    "std::result::Result": "Result", "std::vec::Vec": "Vec", "std::option::Option": "Option",
    "std::convert::Infallible": "Infallible", "std::slice::Iter<'_, &Vote>": "Iter",
    "std::iter::Map": "Map", "core::bool::<impl bool>": "Bool",
    "core::slice::<impl [&Vote]>": "Slice", "std::slice::<impl [&Vote]>": "SliceMut",
    " -> [return: bb": " => ", ", unwind continue];": ";",
    ", unwind terminate(cleanup)];": " !terminate;", ", unwind: bb": " !",
    "std::result::Result<Qc, FormError> as FromResidual<std::result::Result<Infallible, FormError>>": "ResidualQC",
    "std::result::Result<(), FormError> as Try": "TryUnit", "std::result::Result<std::convert::Infallible, crypto::FormError>": "FormResidual",
    "no_retag copy ": "borrow ", "switchInt": "switch", "otherwise: bb": "*:", "goto -> bb": "goto ",
}


_CRYPTO_SCAFFOLD = {
    "form": """0 _123 = const false; _6 = Slice::first(copy _3) => 1;
1 _7 = FormError::TooFew; _5 = Option::<&&Vote>::ok_or::<FormError>(move _6, move _7) => 2;
2 _4 = <Result<&&Vote, FormError> as Try>::branch(move _5) => 3;
3 _8 = discriminant(_4); switch(move _8) -> [0: bb5, 1: bb6, *:4];
4 unreachable;
5 _10 = copy ((_4 as Continue).0: &&message::Vote); _11 = quorum(copy _2) => 7;
6 _9 = copy ((_4 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _9) => 67;
7 _15 = PtrMetadata(copy _3); _14 = @cmp(move _15, copy _11); _16 = FormError::TooFew; _13 = reject_if::<FormError>(move _14, move _16) => 8;
8 _12 = <TryUnit>::branch(move _13) => 9;
9 _17 = discriminant(_12); switch(move _17) -> [0: bb10, 1: bb11, *:4];
10 _23 = PtrMetadata(copy _3); _22 = @cmp(move _23, copy _11); switch(move _22) -> [0: bb13, *:12];
11 _18 = copy ((_12 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _18) => 67;
12 _21 = Not(const false); goto 14;
13 _21 = const false; goto 14;
14 _24 = FormError::TooMany; _20 = reject_if::<FormError>(move _21, move _24) => 15;
15 _19 = <TryUnit>::branch(move _20) => 16;
16 _25 = discriminant(_19); switch(move _25) -> [0: bb17, 1: bb18, *:4];
17 _27 = SliceMut::to_vec(copy _3) => 19;
18 _26 = copy ((_19 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _26) => 67;
19 _30 = &mut _27; _29 = <Vec<&Vote> as DerefMut>::deref_mut(move _30) => 20 !71];
20 _28 = SliceMut::sort_by_key::<u32, @sort>(copy _29, const ZeroSized: @sort) => 21 !71];
21 _31 = types::Bitmap::new(copy _2) => 22 !71];
22 _123 = const true; _33 = &_27; _32 = <&Vec<&Vote> as IntoIterator>::into_iter(move _33) => 23 !76];
23 _34 = move _32; goto 24;
24 _36 = &mut _34; _35 = <Iter as Iterator>::next(copy _36) => 25 !76];
25 _37 = discriminant(_35); switch(move _37) -> [0: bb27, 1: bb26, *:4];
26 _38 = copy ((_35 as Some).0: &&message::Vote); _100 = borrow (*_38); _43 = &((_100).@vote:message::VoteKind); _101 = borrow (*_10); _44 = &((_101).@vote:message::VoteKind); _42 = <VoteKind as PartialEq>::ne(move _43, move _44) => 28 !76];
27 _83 = &_27; _82 = <Vec<&Vote> as Deref>::deref(move _83) => 54 !76];
28 switch(move _42) -> [0: bb29, *:37];
29 _102 = borrow (*_38); _46 = &((_102).@vote:types::Hash32); _103 = borrow (*_10); _47 = &((_103).@vote:types::Hash32); _45 = <Hash32 as PartialEq>::ne(move _46, move _47) => 30 !76];
30 switch(move _45) -> [0: bb31, *:37];
31 _104 = borrow (*_38); _49 = &((_104).@vote:types::EpochId); _105 = borrow (*_10); _50 = &((_105).@vote:types::EpochId); _48 = <EpochId as PartialEq>::ne(move _49, move _50) => 32 !76];
32 switch(move _48) -> [0: bb33, *:37];
33 _106 = borrow (*_38); _52 = copy ((_106).@vote:u64); _107 = borrow (*_10); _53 = copy ((_107).@vote:u64); _51 = Ne(move _52, move _53); switch(move _51) -> [0: bb34, *:37];
34 _108 = borrow (*_38); _55 = copy ((_108).@vote:u64); _109 = borrow (*_10); _56 = copy ((_109).@vote:u64); _54 = Ne(move _55, move _56); switch(move _54) -> [0: bb35, *:37];
35 _110 = borrow (*_38); _58 = &((_110).@vote:types::Hash32); _111 = borrow (*_10); _59 = &((_111).@vote:types::Hash32); _57 = <Hash32 as PartialEq>::ne(move _58, move _59) => 36 !76];
36 switch(move _57) -> [0: bb38, *:37];
37 _41 = const true; goto 39;
38 _112 = borrow (*_38); _60 = &((_112).@vote:types::Hash32); _113 = borrow (*_10); _61 = &((_113).@vote:types::Hash32); _41 = <Hash32 as PartialEq>::ne(move _60, move _61) => 77 !76];
39 _62 = FormError::Mismatch; _40 = reject_if::<FormError>(move _41, move _62) => 40 !76];
40 _39 = <TryUnit>::branch(move _40) => 41 !76];
41 _63 = discriminant(_39); switch(move _63) -> [0: bb42, 1: bb43, *:4];
42 _69 = &_31; _114 = borrow (*_38); _70 = copy ((_114).@vote:u32); _68 = types::Bitmap::get(move _69, move _70) => 44 !76];
43 _64 = copy ((_39 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _64) => 78 !76];
44 switch(move _68) -> [0: bb45, *:48];
45 _72 = &mut _31; _115 = borrow (*_38); _73 = copy ((_115).@vote:u32); _71 = types::Bitmap::set(move _72, move _73) => 46 !76];
46 switch(move _71) -> [0: bb48, *:47];
47 _75 = &_31; _74 = types::Bitmap::is_well_formed(move _75, copy _2) => 49 !76];
48 _67 = const true; goto 50;
49 _67 = Not(move _74); goto 50;
50 _76 = FormError::BadSigner; _66 = reject_if::<FormError>(move _67, move _76) => 51 !76];
51 _65 = <TryUnit>::branch(move _66) => 52 !76];
52 _77 = discriminant(_65); switch(move _77) -> [0: bb24, 1: bb53, *:4];
53 _78 = copy ((_65 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _78) => 79 !76];
54 _81 = Slice::iter(copy _82) => 55 !76];
55 _80 = <Iter as Iterator>::map::<IndividualWire, @signature>(move _81, const ZeroSized: @signature) => 56 !76];
56 _79 = <Map<Iter, @signature> as Iterator>::collect::<Vec<IndividualWire>>(move _80) => 57 !76];
57 _116 = borrow (*_10); _85 = copy ((_116).@vote:message::VoteKind); _117 = borrow (*_10); _86 = copy ((_117).@vote:types::Hash32); _118 = borrow (*_10); _87 = copy ((_118).@vote:types::EpochId); _119 = borrow (*_10); _88 = copy ((_119).@vote:u64); _120 = borrow (*_10); _89 = copy ((_120).@vote:u64); _121 = borrow (*_10); _90 = copy ((_121).@vote:types::Hash32); _122 = borrow (*_10); _91 = copy ((_122).@vote:types::Hash32); _123 = const false; _92 = move _31; _96 = &_79; _95 = <Vec<IndividualWire> as Deref>::deref(copy _96) => 58 !69];
58 _94 = aggregate_certificate(copy _1, copy _95) => 59 !69];
59 _93 = <Result<AggregateWire, FormError> as Try>::branch(move _94) => 60 !69];
60 _97 = discriminant(_93); switch(move _97) -> [0: bb61, 1: bb62, *:4];
61 _99 = move ((_93 as Continue).0: types::signatures::AggregateWire); _84 = Qc { kind: move _85, instance: move _86, epoch: move _87, height: move _88, view: move _89, block_hash: move _90, result: move _91, signers: move _92, agg_sig: copy _99 }; _0 = Result::<Qc, FormError>::Ok(move _84); drop(_79) => 64 !76];
62 _98 = copy ((_93 as Break).0: FormResidual); _0 = <ResidualQC>::from_residual(copy _98) => 63 !68];
63 drop(_92) => 65 !70];
64 _123 = const false; drop(_27) => 67;
65 drop(_79) => 74 !76];
66 _123 = const false; drop(_27) => 67;
67 return;
68! drop(_92) => 70 !terminate;
69! drop(_92) => 70 !terminate;
70! drop(_79) => 76 !terminate;
71! drop(_27) => 72 !terminate;
72! resume;
73 drop(_31) => 66 !71];
74 switch(copy _123) -> [0: bb66, *:73];
75! drop(_31) => 71 !terminate;
76! switch(copy _123) -> [0: bb71, *:75];
77 goto 39;
78 goto 74;
79 goto 74;""",
    "aggregate": """0 _3 = <dyn crypto::Crypto as crypto::Crypto>::aggregate(copy _1, copy _2) => 1;
1 _4 = discriminant(_3); switch(move _4) -> [0: bb4, 1: bb3, *:2];
2 unreachable;
3 _6 = copy ((_3 as Err).0: crypto::AggregationError); _7 = FormError::AggregationFailed(copy _6); _0 = Result::<AggregateWire, FormError>::Err(move _7); goto 5;
4 _5 = move ((_3 as Ok).0: types::signatures::AggregateWire); _0 = Result::<AggregateWire, FormError>::Ok(copy _5); goto 5;
5 return;""",
    "reject": """0 _6 = const false; _6 = const true; _4 = Not(copy _1); _3 = Bool::then_some::<()>(move _4, const ()) => 1 !5];
1 _6 = const false; _5 = move _2; _0 = Option::<()>::ok_or::<E>(move _3, move _5) => 2 !5];
2 return;
3! resume;
4! drop(_2) => 3 !terminate;
5! switch(copy _6) -> [0: bb3, *:4];""",
    "key": """0 _8 = &_2; _9 = &((*_1).1: &types::Hash32); _7 = <&Hash32 as PartialEq>::ne(move _8, move _9) => 1;
1 _10 = CertError::WrongInstance; _6 = reject_if::<CertError>(move _7, move _10) => 2;
2 _5 = <Result<(), CertError> as Try>::branch(move _6) => 3;
3 _11 = discriminant(_5); switch(move _11) -> [0: bb5, 1: bb6, *:4];
4 unreachable;
5 _16 = &_3; _17 = &((*_1).2: &types::EpochId); _15 = <&EpochId as PartialEq>::ne(move _16, move _17) => 7;
6 _12 = copy ((_5 as Break).0: Result<Infallible, crypto::CertError>); _0 = <Result<&types::PublicKey, CertError> as FromResidual<Result<Infallible, CertError>>>::from_residual(copy _12) => 13;
7 _18 = CertError::WrongEpoch; _14 = reject_if::<CertError>(move _15, move _18) => 8;
8 _13 = <Result<(), CertError> as Try>::branch(move _14) => 9;
9 _19 = discriminant(_13); switch(move _19) -> [0: bb10, 1: bb11, *:4];
10 _23 = borrow ((*_1).3: &types::Committee); _21 = Committee::get(copy _23, copy _4) => 12;
11 _20 = copy ((_13 as Break).0: Result<Infallible, crypto::CertError>); _0 = <Result<&types::PublicKey, CertError> as FromResidual<Result<Infallible, CertError>>>::from_residual(copy _20) => 13;
12 _22 = CertError::SignerOutOfRange; _0 = Option::<&types::PublicKey>::ok_or::<CertError>(move _21, move _22) => 13;
13 return;""",
    "verify": """0 _5 = &((_2).@vote:types::Hash32); _6 = &((_2).@vote:types::EpochId); _7 = copy ((_2).@vote:u32); _4 = Verifier::<'_>::key(copy _1, copy _5, copy _6, move _7) => 1;
1 _3 = <Result<&types::PublicKey, CertError> as Try>::branch(move _4) => 2;
2 _8 = discriminant(_3); switch(move _8) -> [0: bb4, 1: bb5, *:3];
3 unreachable;
4 _10 = copy ((_3 as Continue).0: &types::PublicKey); _18 = borrow ((*_1).0: &dyn crypto::Crypto); _15 = Vote::preimage(copy _2) => 6;
5 _9 = copy ((_3 as Break).0: Result<Infallible, crypto::CertError>); _0 = <Result<(), CertError> as FromResidual<Result<Infallible, CertError>>>::from_residual(copy _9) => 11;
6 _14 = &_15; _13 = <Vec<u8> as Deref>::deref(copy _14) => 7 !12];
7 _16 = &((_2).@vote:types::signatures::IndividualWire); _12 = <dyn crypto::Crypto as crypto::Crypto>::verify(copy _18, copy _10, copy _13, copy _16) => 8 !12];
8 _11 = Bool::then_some::<()>(move _12, const ()) => 9 !12];
9 _17 = CertError::BadSignature; _0 = Option::<()>::ok_or::<CertError>(move _11, move _17) => 10 !12];
10 drop(_15) => 11;
11 return;
12! drop(_15) => 13 !terminate;
13! resume;""",
    "preimage": """0 _2 = copy ((_1).@vote:message::VoteKind); _3 = &((_1).@vote:types::Hash32); _4 = &((_1).@vote:types::EpochId); _5 = copy ((_1).@vote:u64); _6 = copy ((_1).@vote:u64); _7 = &((_1).@vote:types::Hash32); _8 = &((_1).@vote:types::Hash32); _0 = vote_preimage(move _2, copy _3, copy _4, move _5, move _6, copy _7, copy _8) => 1;
1 return;""",
    "member": """0 _4 = &((*_1).0: Vec<types::PublicKey>); _3 = <Vec<types::PublicKey> as Deref>::deref(move _4) => 1;
1 _5 = usize_of(copy _2) => 2;
2 _0 = core::slice::<impl [types::PublicKey]>::get::<usize>(copy _3, move _5) => 3;
3 return;""",
    "sort": """0 _3 = borrow (*_2); _0 = copy ((_3).@vote:u32); return;""",
    "signature": """0 _4 = borrow (*_2); _3 = &((_4).@vote:types::signatures::IndividualWire); _0 = <IndividualWire as Clone>::clone(move _3) => 1;
1 return;""",
}


def _vote_term(name, field):
    return name + "." + _VOTE_PATHS[field][1]


def _signed_fields(name, fields):
    terms = [_vote_term(name, field) for field in fields]
    return "⟨" + ", ".join(terms[:5] + ["⟨" + ", ".join(terms[5:]) + "⟩"]) + "⟩"


def crypto_program(mir):
    """Lower checked branches, projections and bitmap traversal at the set-index interface."""
    mir_reader.check_signature_clones(mir)
    shapes = _crypto_shapes(mir)
    for name, (body, _) in shapes.items():
        if body != _CRYPTO_SCAFFOLD[name]:
            raise Unsupported(f"unsupported pool crypto MIR in {name}")
    reads = {name: projections for name, (_, projections) in shapes.items()}
    verified = reads["verify"]
    form = reads["form"]
    if reads["sort"][0, "_0"] != "signer" or form[42, "_70"] != form[45, "_73"]:
        raise Unsupported("expected sorting by signer and one tested/inserted bit per vote")
    sort_key = form[45, "_73"]
    check_fields = _signed_fields("v", [form[bb, f"_{a}"] for bb, a, _ in _FORM_COMPARE])
    first_fields = _signed_fields("first", [form[bb, f"_{b}"] for bb, _, b in _FORM_COMPARE])
    result_fields = _signed_fields("first", [form[57, f"_{i}"] for i in range(85, 92)])
    signed = _signed_fields("x", [reads["preimage"][0, f"_{i}"] for i in range(2, 9)])
    comparisons = {"Lt": "<", "Gt": ">", "Le": "≤", "Ge": "≥", "Eq": "=", "Ne": "≠"}
    lower = comparisons[form[7, "cmp"]]
    upper = comparisons[form[10, "cmp"]]
    index = _vote_term("v", sort_key)
    share = _vote_term("v", reads["signature"][0, "_3"])
    key_index = _vote_term("x", verified[0, "_7"])
    return f"""
/-- The concrete vote wrapper passes these fields to the preimage encoder. -/
def verifyVote (c : ReceiveVote.Config) (x : VotePool.Vote) : Bool :=
  if {_vote_term("x", verified[0, "_5"])} = c.instanceId ∧ {_vote_term("x", verified[0, "_6"])} = c.epoch then
    (c.committee[{key_index}]?).any fun k => c.verify k {signed} {_vote_term("x", verified[7, "_16"])}
  else false

/-- At the set-index abstraction a fresh bitmap starts empty. Its accumulated
    positions are exactly the already visited indices. A successful set with
    well-formed padding is equivalent to an index strictly below n. -/
def bitmapRows (n : Nat) (first : VotePool.Vote) (seen : List Nat) :
    List VotePool.Vote → Bool
  | [] => true
  | v :: rest =>
    if ({check_fields} : VotePool.Fields) = {first_fields} ∧
        {index} ∉ seen ∧ {index} < n then
      bitmapRows n first ({index} :: seen) rest
    else false

/-- The normal success projection of form_qc. The loop sees sorted votes,
    while the certificate fields come from the first input before sorting. -/
def formQC (n : Nat) (agg : VotePool.Aggregate) (vs : List VotePool.Vote) : Option VotePool.QC := do
  let first ← vs.head?
  if vs.length {lower} VotePool.quorum n ∨ vs.length {upper} VotePool.quorum n then none
  else
    let ordered := VotePool.sorted vs
    if bitmapRows n first [] ordered then
      let signature ← agg (ordered.map fun v => {share})
      return ⟨{result_fields}, ordered.map (fun v => {index}), signature⟩
    else none
"""


if __name__ == "__main__":
    raise SystemExit(main())
