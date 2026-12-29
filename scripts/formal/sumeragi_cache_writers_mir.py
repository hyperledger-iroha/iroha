#!/usr/bin/env python3
"""Inventory the writers of the reducer's certificate cache from the pinned rustc MIR.

`CompiledCertCacheProgram` (`sumeragi_cert_cache_mir.py`) compiles every operation on
`Core.cert_cache` and fails unless the statements that name the cache are exactly its reviewed
site list. The cache history of `CompiledIntakeCache` needs four more facts from the same MIR,
which this translator checks, failing with `Unsupported` on anything it does not recognise:

* Precondition: the certificate cache translator's template, site and region checks pass.
* Writers and callers. Every reference to a cache writer (`verify_qc_cached`,
  `verify_tc_cached`, `cache_cert_qc`, `try_form_qc`, `try_form_tc`, `restore_round`,
  `enter_height`) is a direct call statement in a runtime function body, and the (caller,
  writer) pairs are exactly the reviewed `CALLS`. A function value, a reference from a constant
  or compile-time body, and an added or removed call all fail.
* Order at height entry. In `enter_height` the `CertCache::reset` call dominates (over normal
  edges) the `restore_round` call, so the restored certificates are the first insertions of the
  height's cache history.
* The reads that `CompiledIntakeCache.Reads` projects: `Core::config(h)` is
  `configs.get(&h).and_then(ConfigSlot::ready)` and `Core::verifier(config)` is
  `Verifier::new(crypto, &instance, &config.epoch.id, &config.committee)` (`EXPECTED`).
* No whole-`Core` write. No statement assigns a `Core` through a `&mut Core` (`*self = ...`)
  or passes one to `mem::replace`, `mem::swap`, `mem::take`, `ptr::write` or `clone_from`;
  such a write would replace the cache without naming it. The only function that builds a
  `Core` value is `blank`, whose cache is `CertCache::default()` (a site of the cache
  translator).

The generated Lean file lists the writers, the effect each has on the cache as a
`CompiledCertCacheProgram.Op` (or `reset`), the callers and the reviewed call list.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_cert_cache_mir as cache  # noqa: E402
import sumeragi_reducer_mir as reader  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCacheWritersProgram.lean"
MACHINE = cache.MACHINE

# Rust writer -> (Lean constructor, effect on the cache, what it does).
WRITERS = {
    "verify_qc_cached": ("verifyQcCached", "qc", "inserts a QC digest after `verify_qc` accepted it"),
    "verify_tc_cached": ("verifyTcCached", "tc",
                         "inserts the high PrepareQC digest and the TC digest after `verify_tc` accepted"),
    "cache_cert_qc": ("cacheCertQc", "insert", "inserts a QC digest unconditionally (its callers decide)"),
    "try_form_qc": ("tryFormQc", "formedQc", "calls `cache_cert_qc` on the QC `form_qc` returned"),
    "try_form_tc": ("tryFormTc", "formedTc", "inserts the digest of the TC `form_tc` returned"),
    "restore_round": ("restoreRound", "restore",
                      "after `record_matches_tip`, caches the record lock, parent CommitQC and high TC"),
    "enter_height": ("enterHeight", "reset", "resets the cache with capacity `4 n`"),
}

# Reviewed (caller, writer) pairs, in MIR order. Callers are `file::function` names.
CALLS = [
    ("proposal.rs::check_justify::{closure#0}", "verify_tc_cached"),
    ("proposal.rs::check_parent::{closure#0}", "verify_qc_cached"),
    ("restart.rs::restore", "enter_height"),
    ("restart.rs::restore_round", "cache_cert_qc"),
    ("round.rs::commit_height", "verify_qc_cached"),
    ("round.rs::commit_height", "enter_height"),
    ("round.rs::enter_height", "restore_round"),
    ("round.rs::on_block_applied", "enter_height"),
    ("sync.rs::sync_hint", "verify_qc_cached"),
    ("sync.rs::on_sync_response", "verify_qc_cached"),
    ("sync.rs::process_sync_buffer", "verify_qc_cached"),
    ("timeout.rs::on_timeout", "verify_qc_cached"),
    ("timeout.rs::timeout_insert", "try_form_tc"),
    # Older or tied candidate for the alternate, then a new high.
    ("timeout.rs::on_tc", "verify_tc_cached"),
    ("timeout.rs::on_tc", "verify_tc_cached"),
    ("votes.rs::pool_insert", "try_form_qc"),
    ("votes.rs::try_form_qc", "cache_cert_qc"),
    ("votes.rs::retry_certificates", "try_form_qc"),
    ("votes.rs::retry_certificates", "try_form_tc"),
    ("votes.rs::on_qc", "verify_qc_cached"),
]

# Reviewed normalized bodies of the `Core` reads that `CompiledIntakeCache.Reads` models.
EXPECTED = {
    "config": """@Option<&HeightConfig>
bb0: _4 = &Core.configs; _5 = &_2; _3 = BTreeMap::<u64, ConfigSlot>::get::<u64>(move _4, copy _5) => bb1;
bb1: _0 = @Option::<&ConfigSlot>::and_then::<&HeightConfig, for<'a> fn(&'a ConfigSlot) -> @Option<&'a HeightConfig> {ConfigSlot::ready}>(move _3, ConfigSlot::ready) => bb2;
bb2: return;""",
    "verifier": """Verifier<'_>
bb0: _7 = no_retag copy Core.crypto; _9 = copy (_7.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _3 = &(*_9); _4 = &Core.instance; _8 = no_retag copy HeightConfig.epoch; _10 = copy (_8.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _11 = copy _10 as *const () (PtrToPtr); _12 = copy _11 as usize (Transmute); _13 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _14 = BitAnd(copy _12, copy _13); _15 = Eq(copy _14, const 0_usize); assert(copy _15, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _12) success bb2;
bb1: return;
bb2: _16 = copy _10 as *const () (PtrToPtr); _17 = copy _16 as usize (Transmute); _18 = Eq(copy _17, const 0_usize); _19 = BitAnd(copy _18, const true); _20 = Not(copy _19); assert(copy _20, "null reference produced") success bb3;
bb3: _5 = &((*_10).1: types::EpochId); _6 = &HeightConfig.committee; _0 = Verifier::<'_>::new(copy _3, copy _4, copy _5, copy _6) => bb1;""",
}

READS = {
    "config": ("mod.rs", "config", "_1: &Core, _2: u64"),
    "verifier": ("mod.rs", "verifier", "_1: &Core, _2: &HeightConfig"),
}

CORE_BUILDERS = ["restart.rs::blank"]
WHOLE_CORE_WRITES: list[str] = []

NORMAL = r" -> \[return: (bb\d+), unwind(?:: bb\d+| continue| unreachable)\];"
LEAN_RESERVED = {"at", "by", "do", "end", "fun", "have", "if", "in", "let", "match", "open",
                 "show", "then", "else", "from", "where", "with", "for", "unless", "return"}


def insist(ok, message):
    if not ok:
        raise Unsupported("cache writers MIR: " + str(message))


def short_name(full):
    return re.sub(r"^[\w:]*<impl at ([\w/.]+):\d+:\d+: \d+:\d+>::",
                  lambda m: m[1].rsplit("/", 1)[-1] + "::", full)


def reference(name):
    """Every spelling rustc uses for the inherent `Core` method `name`, not its nested items."""
    owner = r"(?:(?:machine::)?Core|(?:machine::)?\w+::<impl (?:machine::)?Core>)"
    return re.compile(r"(?<![\w:])" + owner + "::" + re.escape(name) + r"(?![\w])(?!::(?!<))")


def headers(mir):
    """Start offsets of every item header (`fn` and `const`), with kind, name and the CTFE marker."""
    out = []
    for hit in re.finditer(r"^(?:fn (.+?)\(.*\) -> .+ \{|const (.+?): .+ = (?:\{|.+;))$", mir, re.M):
        before = mir[:hit.start()].rstrip("\n").rsplit("\n", 1)[-1]
        kind, name = ("fn", hit[1]) if hit[1] is not None else ("const", hit[2])
        out.append((hit.start(), kind, name, before == "// MIR FOR CTFE"))
    insist(len(out) == len(re.findall(r"^(?:fn|const) ", mir, re.M)), "unparsed item header")
    return out


def enclosing(mir, items, offset):
    found = [item for item in items if item[0] <= offset]
    insist(found, f"reference outside any item at {offset}")
    start, kind, name, ctfe = found[-1]
    end = mir.find("\n}\n", start)
    insist(start <= offset < end, f"reference outside any item body at {offset}")
    insist(kind == "fn", f"writer referenced from constant {name}")
    insist(not ctfe, f"writer referenced from compile-time MIR of {name}")
    return name


def calls(mir):
    """(caller, writer) for every reference to a writer; each must be a direct call statement."""
    items = headers(mir)
    found = []
    for name in WRITERS:
        for hit in reference(name).finditer(mir):
            start = mir.rfind("\n", 0, hit.start()) + 1
            end = mir.find("\n", hit.end())
            line = mir[start:end]
            callee = mir[hit.start():hit.end()]
            insist(re.fullmatch(r"        _\d+ = " + re.escape(callee) + r"\(.*\)" + NORMAL, line),
                   f"non-call reference to {name}: {line.strip()}")
            found.append((start, short_name(enclosing(mir, items, start)), name))
    return [(caller, name) for _, caller, name in sorted(found)]


def successors(end):
    """Normal successors of a raw MIR terminator; unwind and diverging edges are not followed."""
    if end in ("return;", "unreachable;"):
        return []
    if end.startswith("switchInt("):
        return re.findall(r"(bb\d+)", end.split("->", 1)[1])
    jump = re.fullmatch(r"goto -> (bb\d+);", end)
    if jump:
        return [jump[1]]
    normal = re.search(r"-> \[(?:return|success): (bb\d+), unwind(?:: bb\d+| continue| unreachable)\];$", end)
    if normal:
        return [normal[1]]
    if re.search(r"\) -> (?:bb\d+|unwind (?:continue|unreachable|bb\d+));$", end):
        return []
    raise Unsupported(f"cache writers MIR: unrecognized terminator {end}")


def reachable(graph, start, removed):
    seen, todo = set(), [start]
    while todo:
        block = todo.pop()
        if block in seen or block == removed:
            continue
        insist(block in graph, f"edge to missing block {block}")
        seen.add(block)
        todo.extend(successors(graph[block][-1]))
    return seen


def reset_before_restore(mir):
    """Every normal path of `enter_height` to its `restore_round` call runs `CertCache::reset`."""
    _, _, _, body = cache.find(mir, MACHINE + "round.rs", "enter_height", "_1: &mut Core, _2: u64, _3: bool")
    graph = reader.blocks(body)
    resets = [b for b, lines in graph.items() if any("CertCache::reset(" in line for line in lines)]
    restores = [b for b, lines in graph.items() if any(reference("restore_round").search(line) for line in lines)]
    insist(len(resets) == 1 and len(restores) == 1, f"enter_height: resets {resets}, restores {restores}")
    insist(restores[0] in reachable(graph, "bb0", None), "enter_height: restore_round is unreachable")
    insist(restores[0] not in reachable(graph, "bb0", resets[0]),
           "enter_height: restore_round is reachable without the cache reset")
    return resets[0], restores[0]


def reads(mir):
    out = {}
    for alias, (file, name, params) in READS.items():
        out[alias] = cache.program(mir, MACHINE + file, name, params)
    return out


def whole_core(mir):
    """Whole-`Core` writes through a reference, and functions that build a `Core` value."""
    writes, builders = [], []
    for full, params, _, body in cache.functions(mir):
        types = {a: t.strip() for a, t in re.findall(r"(_\d+): ([^,]+)", params)}
        types.update({a: t.strip() for a, t in re.findall(r"let (?:mut )?(_\d+): ([^;]+);", body)})
        for line in body.splitlines():
            row = line.strip()
            target = re.match(r"\(\*(_\d+)\) = ", row)
            if target and re.fullmatch(r"&mut (?:machine::)?Core", types.get(target[1], "")):
                writes.append(f"{short_name(full)} | {row}")
            if re.search(r"(?:mem|ptr)::(?:replace|swap|take|write)::<(?:machine::)?Core>", row) or \
                    re.search(r"<(?:machine::)?Core as (?:std::clone::)?Clone>::clone_from", row):
                writes.append(f"{short_name(full)} | {row}")
            if re.search(r"= (?:machine::)?Core \{", row):
                builders.append(short_name(full))
    return writes, sorted(set(builders))


def lean_ident(caller):
    """`votes.rs::on_qc` -> `onQc`; `proposal.rs::check_parent::{closure#0}` -> `checkParentClosure0`."""
    path = caller.split("::", 1)[1]
    words = []
    for part in path.split("::"):
        closure = re.fullmatch(r"\{closure#(\d+)\}", part)
        words.extend(["closure" + closure[1]] if closure else part.split("_"))
    insist(all(re.fullmatch(r"[a-z0-9]+", w) for w in words), f"caller name {caller}")
    name = words[0] + "".join(w[:1].upper() + w[1:] for w in words[1:])
    return f"«{name}»" if name in LEAN_RESERVED else name


def check(mir):
    cache.generate(mir)
    found = calls(mir)
    insist(found == CALLS, "writer calls differ from the reviewed list:\n"
           + "\n".join(f"  {c} -> {w}" for c, w in found))
    reset_before_restore(mir)
    actual = reads(mir)
    for alias, text in EXPECTED.items():
        insist(actual[alias] == text, f"Core::{alias} differs from its template:\n{actual[alias]}")
    writes, builders = whole_core(mir)
    insist(writes == WHOLE_CORE_WRITES, "whole-Core writes:\n" + "\n".join(writes))
    insist(builders == CORE_BUILDERS, f"functions building a Core: {builders}")
    return found


def render(found):
    callers = []
    for caller, _ in found:
        if caller not in callers:
            callers.append(caller)
    idents = [lean_ident(c) for c in callers]
    insist(len(set(idents)) == len(idents), f"caller names collide: {idents}")
    ident = dict(zip(callers, idents))
    writer_rows = "\n".join(f"  /-- `{rust}`: {doc}. -/\n  | {lean}" for rust, (lean, _, doc) in WRITERS.items())
    effect_rows = "\n".join(f"  | .{lean} => .{effect}" for lean, effect, _ in WRITERS.values())
    caller_rows = "\n".join(f"  /-- `{c}` -/\n  | {ident[c]}" for c in callers)
    call_rows = ",\n".join(f"  (.{ident[c]}, .{WRITERS[w][0]})" for c, w in found)
    builders = ", ".join(f'"{b}"' for b in CORE_BUILDERS)
    writes = ", ".join('"' + w.replace('"', '\\"') + '"' for w in WHOLE_CORE_WRITES)
    return f"""-- Generated by scripts/formal/sumeragi_cache_writers_mir.py from the pinned reducer MIR. Do not edit.

/-! # Writers of the certificate cache

Every reducer function that changes `Core.cert_cache`, the effect each has on the cache as a
`CompiledCertCacheProgram.Op` (`reset` for `enter_height`), and every call of one, read from the
MIR and checked against the reviewed list. The translator also checks that the certificate cache
translator's site inventory holds, that `enter_height` resets the cache before it calls
`restore_round`, the templates of `Core::config` and `Core::verifier`, and that no statement
writes a whole `Core` through a reference. -/
namespace Sumeragi.CompiledCacheWritersProgram

/-- The reducer functions that change `Core.cert_cache`. -/
inductive Writer where
{writer_rows}
  deriving DecidableEq, Repr

/-- What a writer does to the cache. `insert` is `CertCache::insert` of the given digest;
the others are the `CompiledCertCacheProgram.Op` of the same name and `reset`. -/
inductive Effect where
  | qc
  | tc
  | insert
  | formedQc
  | formedTc
  | restore
  | reset
  deriving DecidableEq, Repr

def Writer.effect : Writer → Effect
{effect_rows}

/-- Every function that calls a writer. -/
inductive Caller where
{caller_rows}
  deriving DecidableEq, Repr

/-- Every reference to a writer in the reducer MIR, all direct calls, in MIR order. -/
def calls : List (Caller × Writer) := [
{call_rows}
]

/-- The functions that build a `Core` value; its cache is `CertCache::default()`. -/
def coreBuilders : List String := [{builders}]

/-- Statements that write a whole `Core` through a reference. -/
def wholeCoreWrites : List String := [{writes}]

end Sumeragi.CompiledCacheWritersProgram
"""


def generate(mir):
    return render(check(mir))


def main(argv=None):
    return cache.cli(__doc__, generate, OUTPUT, "compiled certificate cache writers match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
