#!/usr/bin/env python3
"""Compile what `Core::on_vote` checks before it verifies a share and before it pools it.

`FormationReentry.Remote x v` says that a share is at the formation height, is
`ReceiveVote.Valid` for this receiver, and that its verification was reached (`SeenBy`).
`CompiledOnVote.remote` derives it from a compiled `on_vote` run that reached
`pool_insert(self, &x)`. `CompiledPoolProgram.admits` (package `pool`) already gives the
decision to call `pool_insert`; what it does not give is *when the verification call itself
runs*, which is what an observation "the verification call is a reached event" must be
about. This translator reads the `on_vote` body from the unoptimized dev-profile reducer MIR
and emits into `formal/lean/Sumeragi/CompiledOnVoteProgram.lean`:

* `reachesVerify s n x`: the condition under which normal execution reaches the
  `Verifier::verify_vote(&verifier, &x)` call;
* `reachesInsert verify s n x`: the condition under which normal execution reaches the
  `pool_insert(self, &x)` call (`CompiledOnVote.reachesInsert_eq` proves it equal to
  `admits`, the other compiled reading of the same body);
* `guardedCalls`: the two calls, their basic blocks and the vote argument each passes.

It fails with `Unsupported` unless all of the following hold:

* The body is the reviewed one: `sumeragi_pool_mir.decode_caller` checks every block's
  statements, terminator and edges (a swapped two-way Boolean switch is read with its actual
  polarity; a changed comparison operator at a guard is read as it is).
* There is exactly one call of `Verifier::verify_vote` and exactly one call of
  `Core::pool_insert`, each the terminator of a normal (non-cleanup) block. Each passes `&_2`,
  the `Vote` parameter, borrowed in the same block. The verifier is the result of
  `Core::verifier(&*self, &self.cfg)`, where `cfg` is read from the `Core` aggregate layout.
  The verification result is tested by `Result::is_err` and the next block switches on it.
* Every block reached on a normal edge from `bb0` is interpreted: the guard blocks below, a
  block with one normal successor (goto, call, drop), or a leaf (`return`, `unreachable`).
  A two-way switch outside the guards (the proxy reply) is accepted only if both
  continuations give the same condition; otherwise the result names it and is rejected.
  Cleanup blocks contain neither call.

Usage: `--check` (compare with the generated file, exit 1 on any difference or unsupported
MIR), `--write` (regenerate), `--mir FILE` (use a retained reducer MIR instead of compiling).
Prerequisites: Python 3.11+, and for a fresh compile the pinned Rust toolchain.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_pool_mir as pool  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
OUTPUT = common.ROOT / "formal/lean/Sumeragi/CompiledOnVoteProgram.lean"
METHOD = "on_vote"

VERIFY_CALL = re.compile(
    r"_(\d+) = Verifier::<'_>::verify_vote\(move _(\d+), copy _(\d+)\) -> \[return: bb(\d+), unwind: bb53\];")
INSERT_CALL = re.compile(
    r"_(\d+) = votes::<impl Core>::pool_insert\(copy _1, copy _(\d+)\) -> \[return: bb(\d+), unwind: bb53\];")
VERIFIER_CALL = re.compile(
    r"_(\d+) = Core::verifier\(move _(\d+), copy _(\d+)\) -> \[return: bb(\d+), unwind: bb53\];")
IS_ERR_CALL = re.compile(
    r"_(\d+) = std::result::Result::<\(\), CertError>::is_err\(move _(\d+)\) -> \[return: bb(\d+), unwind: bb53\];")

# The guards of the reviewed body (block numbers are fixed by `decode_caller`).
GUARDS = {1, 3, 4, 5, 6, 9, 11, 15, 18, 21, 23, 25, 34, 38, 39, 44, 47, 49}


def insist(value, message):
    if not value:
        raise Unsupported("on_vote MIR: " + str(message))


def body_blocks(mir):
    item = pool.caller_item(mir, METHOD, pool.SIGNATURES[METHOD])
    return pool.caller_blocks(item)


def find_call(blocks, pattern, name):
    """The unique block whose terminator is the named call; no other statement mentions it."""
    hits = []
    for n, (cleanup, body) in blocks.items():
        for k, statement in enumerate(body):
            if name in statement:
                insist(not cleanup, f"{name} in a cleanup block")
                insist(k == len(body) - 1, f"{name} is not a terminator")
                match = pattern.fullmatch(statement)
                insist(match, f"unexpected {name} call: {statement}")
                hits.append((n, match))
    insist(len(hits) == 1, f"expected exactly one {name} call, found {len(hits)}")
    return hits[0]


def borrows_vote(body, local):
    """`_local = &_2;` (the `Vote` parameter) in this block."""
    return f"_{local} = &_2;" in body


def check_calls(mir, blocks):
    layout = pool.fields(mir, "Core")
    insist("cfg" in layout, "Core has no cfg field")
    cfg = layout["cfg"]
    verify_block, verify = find_call(blocks, VERIFY_CALL, "verify_vote")
    insert_block, insert = find_call(blocks, INSERT_CALL, "pool_insert")
    body = blocks[verify_block][1]
    insist(borrows_vote(body, verify[3]), "verify_vote does not receive &x")
    insist(f"_{verify[2]} = &_" in " ".join(body), "verify_vote receiver is not a borrowed local")
    receiver = re.search(rf"_{verify[2]} = &_(\d+);", " ".join(body))
    insist(receiver, "verify_vote receiver")
    # The verifier local is the result of the unique Core::verifier call, on the active config.
    verifier_block, verifier = find_call(blocks, VERIFIER_CALL, "Core::verifier")
    insist(verifier[1] == receiver[1], "verify_vote does not use Core::verifier's result")
    insist(int(verifier[4]) == verify_block, "Core::verifier does not return into the verify_vote block")
    vbody = blocks[verifier_block][1]
    insist(f"_{verifier[2]} = &(*_1);" in vbody, "Core::verifier is not called on self")
    insist(f"_{verifier[3]} = &((*_1).{cfg}: types::HeightConfig);" in vbody,
           "Core::verifier is not called on self.cfg")
    # The result is tested by is_err and the next block switches on that test.
    err_block, err = find_call(blocks, IS_ERR_CALL, "is_err")
    insist(int(verify[4]) == err_block, "verify_vote does not return into the is_err block")
    insist(f"_{err[2]} = &_{verify[1]};" in blocks[err_block][1], "is_err does not test verify_vote's result")
    tested = blocks[int(err[3])][1]
    insist(tested == [f"switchInt(move _{err[1]}) -> [0: bb39, otherwise: bb49];"]
           or tested == [f"switchInt(move _{err[1]}) -> [0: bb49, otherwise: bb39];"],
           "the verification result is not switched on directly")
    insist(int(err[3]) == 38, "verification test block")
    ibody = blocks[insert_block][1]
    insist(borrows_vote(ibody, insert[2]), "pool_insert does not receive &x")
    return verify_block, insert_block


def reach(graph, target):
    """Decision tree (Lean Bool text) for normal execution from bb0 reaching `target`."""

    def visit(i, state, depth=0):
        insist(depth <= 180, "unexpected cycle")
        if i == target:
            return "true"
        b = graph[i]

        def goto(j, **changes):
            return visit(j, {**state, **changes}, depth + 1)

        def boolean(test):
            # Every two-way Boolean switch here has [0: ..., otherwise: ...].
            insist(len(b.successors) == 2, f"bb{i} is not a two-way switch")
            return pool.condition(test, goto(b.successors[1]), goto(b.successors[0]))

        def options(name):
            insist(len(b.successors) == 3, f"bb{i} is not a variant switch")
            yes, no, impossible = b.successors
            insist(graph[impossible].successors == () and impossible == 58, f"variant dispatch bb{i}")
            return pool.condition(name, goto(yes), goto(no))

        def rel(left, right):
            return pool.compare(b.comparison, left, right)

        if i in GUARDS:
            if i == 1:
                return boolean(rel("x.fields.view.toNat", "(min (2^64-1) (s.view.toNat+1))"))
            if i == 3:
                return goto(b.successors[0], window="false")
            if i == 4:
                return goto(b.successors[0], window=rel("(min (2^64-1) (x.fields.view.toNat+1))", "s.view.toNat"))
            if i == 5:
                return boolean(rel("x.fields.height", "s.height"))
            if i == 6:
                return boolean(state["window"])
            if i == 9:
                return boolean(rel("x.signer", "n"))
            if i in {11, 15, 18, 23, 44, 47}:
                return boolean(f"replyGuard{i}")
            if i in {21, 25, 49}:
                return options(f"replyVariant{i}")
            if i == 34:
                return boolean("(slot.any (fun old => poolSameValue old x))")
            if i == 38:
                return boolean("(!(verify x))")
            if i == 39:
                return options("slot.isSome")
        if not b.successors:
            # return, unreachable: normal execution ends without reaching the target.
            return "false"
        # goto, call or drop: the first edge is the normal one.
        return goto(b.successors[0])

    tree = pool.render_tree(visit(0, {"window": "false"}))
    insist(not re.search(r"replyGuard|replyVariant", tree), f"an unmodelled branch decides reaching bb{target}")
    return tree


def generate(mir):
    graph = pool.decode_caller(mir, METHOD)
    blocks = body_blocks(mir)
    insist(set(blocks) == set(graph), "decoded and raw blocks differ")
    for n in blocks:
        b = graph[n]
        cleanup, body = blocks[n]
        if cleanup:
            continue
        terminator = body[-1]
        insist(n in GUARDS or len(b.successors) <= 1 or terminator.startswith(("drop(", "_")),
               f"uninterpreted switch bb{n}: {terminator}")
    verify_block, insert_block = check_calls(mir, blocks)
    verify_tree = reach(graph, verify_block)
    insert_tree = reach(graph, insert_block)
    insist("verify x" not in verify_tree, "the verification decision precedes its own call")
    return f"""-- Generated by scripts/formal/sumeragi_on_vote_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledPoolProgram

/-! # What `Core::on_vote` checks before it verifies a share and before it pools it

Read from the `on_vote` body (the reviewed rows of `sumeragi_pool_mir`): the guards on the
normal path from the entry to the `Verifier::verify_vote(&self.verifier(&self.cfg), &x)` call
and to the `pool_insert(self, &x)` call. The proxy-reply branch decides neither. `n` is
`Core::n()`, `verify` the compiled verification decision (`CompiledPoolProgram.verifyVote` of
the receiver's configuration). -/
namespace Sumeragi.CompiledOnVoteProgram
open VotePool
open CompiledPoolProgram (poolGet poolSameValue)

/-- Normal execution of `on_vote(x)` reaches its `verify_vote` call (bb{verify_block}). -/
def reachesVerify (s : ReceiveVote.Core) (n : Nat) (x : Vote) : Bool :=
  let slot := poolGet s.votes x.fields.kind x.fields.view x.signer
  {verify_tree}

/-- Normal execution of `on_vote(x)` reaches its `pool_insert(self, &x)` call (bb{insert_block}). -/
def reachesInsert (verify : Vote → Bool) (s : ReceiveVote.Core) (n : Nat) (x : Vote) : Bool :=
  let slot := poolGet s.votes x.fields.kind x.fields.view x.signer
  {insert_tree}

/-- The two guarded calls, as (callee, basic block, vote argument). Both receive `&x`. -/
def guardedCalls : List (String × Nat × String) :=
  [("Verifier::verify_vote", {verify_block}, "x"), ("Core::pool_insert", {insert_block}, "x")]

end Sumeragi.CompiledOnVoteProgram
"""


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled on_vote guards match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
