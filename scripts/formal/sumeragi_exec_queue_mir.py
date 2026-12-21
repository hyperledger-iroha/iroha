#!/usr/bin/env python3
"""Compile the ExecSched commit queue and Kernel::collect from dev-profile MIR.

Input: the driver slice of a dev-profile ``iroha_core`` MIR (every body of
``crates/iroha_core/src/sumeragi/driver/*.rs``, rustc 1.99.1,
``-Copt-level=0 -Cdebug-assertions=yes -Coverflow-checks=yes``). The slice
comes from ``--mir`` (a slice written by ``--slice``), from ``--mir-core`` (a
whole ``iroha_core`` MIR, sliced by ``slice_driver``, which states the one
slicing rule), or, for ``--check`` without either, from a fresh compile of
``iroha_core`` with the pinned compiler (``sumeragi_reducer_mir.compile_library``,
as ``sumeragi_commit_route_ir.py`` does; this runs cargo).

Outputs:

* ``CompiledExecQueueProgram.lean``: ``ExecSched::done``,
  ``ExecDone::into_recovery_refusal``, ``ExecSched::commit``,
  ``ExecSched::take_events`` and ``ExecSched::new``;
* ``CompiledCollectProgram.lean``: ``Kernel::collect``;
* ``CompiledCommitStageProgram.lean``: ``ExecSched::done`` and
  ``ExecSched::commit_step`` with the stage cursor (``stage``, ``appended``)
  also modelled, with ``commit``, ``take_events`` and ``new``.

Semantics are those of a normal return; ``none`` marks a path without one
(a panic or a diverging call). The modelled ExecSched state is ``running``,
``commits``, ``applied``, ``halted`` and ``events`` (plus ``stage`` and
``appended`` in the stage program); the modelled Kernel state is ``local``
and the modelled part of ``exec``.

Statements on a path are interpreted one at a time. A region is summarised
instead when it is a match arm or a callee that cannot write ``commits``
or ``applied``, or the body of a switch on a value the model does not
track. The summary is checked over the region's MIR and every driver body
it can reach with ``&mut ExecSched``: it writes neither ``commits`` nor
``applied``, does not construct ``BlockApplied`` and does not take the event
vector. Such a region may set ``running`` and ``halted`` (oracle values),
set the return value (oracle), and push events, each a fresh aggregate of
another ``Event`` variant (an oracle list of ``Quiet`` events). In the stage
program a region that touches only ``running`` is walked, not summarised.
Any MIR shape outside this vocabulary raises ``Unsupported``.

Global checks over the whole slice, also fail-closed, are listed in
``global_checks`` and ``stage_checks`` (the latter fails if the slice calls
``Kernel::deliver`` outside ``driver/tests``).
"""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledExecQueueProgram.lean"
COLLECT_OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCollectProgram.lean"
STAGE_OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCommitStageProgram.lean"
SOURCES = (
    "crates/iroha_core/src/sumeragi/driver/exec.rs",
    "crates/iroha_core/src/sumeragi/driver/mod.rs",
    "crates/iroha_core/src/sumeragi/driver/traits.rs",
    "crates/iroha_sumeragi/src/api.rs",
    "crates/iroha_sumeragi/src/message.rs",
    "crates/iroha_sumeragi/src/availability/artifact/custody.rs",
)

EXEC = "ExecSched"
KERNEL = "driver::Kernel"
EVENT = "iroha_sumeragi::api::Event"
RUNNING = "sumeragi::driver::exec::Running"
DONE = "sumeragi::driver::exec::ExecDone"
PUBERR = "sumeragi::driver::traits::PublicationError"
MODELED = ("running", "commits", "applied", "halted", "events")
# The commit-stage program also tracks the stage cursor of the front job.
STAGE_MODELED = MODELED + ("stage", "appended")
STAGE_OPS = ("Prepare", "Append", "Commit")


class Unsupported(RuntimeError):
    """The MIR has a shape this translator does not interpret."""


# ================================================================ parsing


@dataclass
class Block:
    rows: list[str]
    term: str
    cleanup: bool


@dataclass
class Fn:
    name: str
    params: list[tuple[int, str]]
    ret: str
    locals: dict[int, str]
    blocks: dict[int, Block]

    def short(self) -> str:
        return self.name.rsplit("::", 1)[-1]


HEAD = re.compile(r"fn (.+?)\(((?:_\d+: .*?)?)\) -> (.+) \{")
SKIP = ("StorageLive(", "StorageDead(")


def split_top(text: str, sep: str = ",") -> list[str]:
    """Split at top-level separators outside brackets and string literals."""
    out, cur, depth, quote, i = [], [], 0, False, 0
    while i < len(text):
        ch = text[i]
        if quote:
            cur.append(ch)
            if ch == "\\":
                cur.append(text[i + 1])
                i += 1
            elif ch == '"':
                quote = False
        elif ch == '"':
            quote = True
            cur.append(ch)
        elif ch in "([{<":
            depth += 1
            cur.append(ch)
        elif ch in ")]}>" and not (ch == ">" and i and text[i - 1] == "-"):
            depth -= 1
            cur.append(ch)
        elif ch == sep and depth == 0:
            out.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
        i += 1
    if "".join(cur).strip():
        out.append("".join(cur).strip())
    return out


def functions(mir: str) -> list[Fn]:
    lines = mir.splitlines()
    out: list[Fn] = []
    i = 0
    while i < len(lines):
        if not lines[i].startswith("fn "):
            i += 1
            continue
        head = HEAD.fullmatch(lines[i])
        if not head:
            raise Unsupported(f"function header {lines[i][:100]}")
        params = []
        for part in split_top(head[2]) if head[2] else []:
            local, _, ty = part.partition(": ")
            params.append((int(local[1:]), ty))
        decls = dict(params)
        blocks: dict[int, Block] = {}
        cur: list[str] | None = None
        number, cleanup = 0, False
        j = i + 1
        while lines[j] != "}":
            line = lines[j]
            if cur is None and (m := re.fullmatch(r"\s+let (?:mut )?_(\d+): (.+);", line)):
                decls[int(m[1])] = m[2]
            elif m := re.fullmatch(r"    bb(\d+)( \(cleanup\))?: \{", line):
                cur, number, cleanup = [], int(m[1]), bool(m[2])
            elif line == "    }" and cur is not None:
                if not cur:
                    raise Unsupported(f"empty block bb{number} in {head[1]}")
                blocks[number] = Block(cur[:-1], cur[-1], cleanup)
                cur = None
            elif cur is not None:
                row = line.strip()
                if not row.startswith(SKIP):
                    cur.append(row)
            j += 1
        out.append(Fn(head[1], params, head[3], decls, blocks))
        i = j + 1
    if not out:
        raise Unsupported("no MIR functions")
    return out


def find(fns: list[Fn], method: str, first: str, path: str) -> Fn:
    hits = [
        f
        for f in fns
        if f.name.endswith(f">::{method}") and f"driver/{path}:" in f.name and f.params and f.params[0][1] == first
    ]
    if len(hits) != 1:
        raise Unsupported(f"{method}: {len(hits)} candidates")
    return hits[0]


def scheduler_constructor(fns: list[Fn], done: Fn) -> Fn:
    """Bind new to the reviewed ExecSched impl even when its source span moves."""
    name = done.name.removesuffix("::done") + "::new"
    hits = [f for f in fns if f.name == name]
    signature = [(1, "u64"), (2, "Backoff"), (3, "ExecutionRegistrations")]
    if len(hits) != 1 or hits[0].params != signature or hits[0].ret != EXEC:
        raise Unsupported("ExecSched::new")
    return hits[0]


# ================================================================ places


def matching(text: str, start: int) -> int:
    depth = 0
    for i in range(start, len(text)):
        depth += text[i] == "("
        depth -= text[i] == ")"
        if depth == 0:
            return i
    raise Unsupported(f"unbalanced {text[:60]}")


def parse_place(text: str):
    """('local', n) | ('deref', p) | ('field', p, k, ty) | ('down', p, variant)."""
    text = text.strip()
    if m := re.fullmatch(r"_(\d+)", text):
        return ("local", int(m[1]))
    if not (text.startswith("(") and text.endswith(")")) or matching(text, 0) != len(text) - 1:
        raise Unsupported(f"place {text[:100]}")
    inner = text[1:-1]
    if inner.startswith("*"):
        return ("deref", parse_place(inner[1:]))
    if inner.startswith("("):
        end = matching(inner, 0)
        base, rest = inner[: end + 1], inner[end + 1 :]
    elif m := re.match(r"_\d+", inner):
        base, rest = m[0], inner[m.end() :]
    else:
        raise Unsupported(f"place {text[:100]}")
    if m := re.fullmatch(r"\.(\d+): (.+)", rest, re.S):
        return ("field", parse_place(base), int(m[1]), m[2])
    if m := re.fullmatch(r" as (\w+)", rest):
        return ("down", parse_place(base), m[1])
    raise Unsupported(f"place {text[:100]}")


def root(place) -> int:
    while place[0] != "local":
        place = place[1]
    return place[1]


def self_path(place, base: int) -> list[int] | None:
    """Field indices below `(*_base)`, outermost first, or None."""
    path = []
    while place[0] in ("field", "down"):
        if place[0] == "field":
            path.append(place[2])
        place = place[1]
    if place == ("deref", ("local", base)):
        return path[::-1]
    return None


# ================================================================ terminators


@dataclass
class Term:
    kind: str
    targets: list[int] = field(default_factory=list)
    values: list[int | None] = field(default_factory=list)
    op: str = ""
    dest: str = ""
    func: str = ""
    args: list[str] = field(default_factory=list)


def parse_term(text: str) -> Term:
    if m := re.fullmatch(r"goto -> bb(\d+);", text):
        return Term("goto", [int(m[1])])
    if text == "return;":
        return Term("return")
    if text == "unreachable;" or text.startswith(("resume;", "terminate")):
        return Term("abort")
    if m := re.fullmatch(r"switchInt\((.+?)\) -> \[(.+)\];", text):
        targets, values = [], []
        for arm in split_top(m[2]):
            value, _, bb = arm.partition(": ")
            values.append(None if value == "otherwise" else int(re.sub(r"_[ui](\d+|size)$", "", value)))
            targets.append(int(bb.removeprefix("bb")))
        return Term("switch", targets, values, op=m[1])
    if m := re.fullmatch(r"drop\((.+)\) -> (?:\[return: bb(\d+), unwind[^\]]*\]|bb(\d+));", text):
        return Term("drop", [int(m[2] or m[3])], op=m[1])
    if m := re.fullmatch(r"assert\((.+?), .*\) -> \[success: bb(\d+), unwind[^\]]*\];", text):
        return Term("assert", [int(m[2])], op=m[1])
    if m := re.fullmatch(r"(\S+) = (.+\)) -> (?:\[return: bb(\d+), unwind[^\]]*\]|bb(\d+)|unwind [^;]+);", text):
        call = m[2]
        depth = 0
        for start in range(len(call) - 1, -1, -1):
            depth += call[start] == ")"
            depth -= call[start] == "("
            if depth == 0:
                break
        if m[4]:
            # a bare successor of a call is its unwind edge: the call diverges
            return Term("call", [], dest=m[1], func=call[:start], args=split_top(call[start + 1 : -1]), op=f"unwind {m[4]}")
        target = m[3]
        return Term(
            "call",
            [int(target)] if target else [],
            dest=m[1],
            func=call[:start],
            args=split_top(call[start + 1 : -1]),
        )
    raise Unsupported(f"terminator {text[:120]}")


# ================================================================ CFG facts


def normal_cfg(fn: Fn) -> dict[int, list[int]]:
    cfg = {}
    for n, b in fn.blocks.items():
        if b.cleanup:
            continue
        t = parse_term(b.term)
        if t.op.startswith("unwind ") and not fn.blocks[int(t.op.split()[1])].cleanup:
            raise Unsupported(f"{fn.short()} bb{n}: bare call successor is a normal block")
        if any(fn.blocks[s].cleanup for s in t.targets):
            raise Unsupported(f"{fn.short()} bb{n}: normal edge into a cleanup block")
        # an edge into `unreachable` is undefined behaviour: no execution takes it
        cfg[n] = [s for s in t.targets if not (fn.blocks[s].term == "unreachable;" and not fn.blocks[s].rows)]
    return cfg


def reach(cfg, start: int, stop=frozenset(), cut=frozenset()) -> set[int]:
    seen, todo = set(), [start]
    while todo:
        b = todo.pop()
        if b in seen or b in stop:
            continue
        seen.add(b)
        todo.extend(s for s in cfg[b] if (b, s) not in cut)
    return seen


def postdominators(cfg) -> dict[int, int | None]:
    exit_ = -1
    nodes = list(cfg)
    succ = {n: (cfg[n] or [exit_]) for n in nodes}
    full = set(nodes) | {exit_}
    pdom = {n: set(full) for n in nodes}
    pdom[exit_] = {exit_}
    changed = True
    while changed:
        changed = False
        for n in sorted(nodes, reverse=True):
            new = set.intersection(*(pdom[s] for s in succ[n])) | {n}
            if new != pdom[n]:
                pdom[n], changed = new, True
    ipdom: dict[int, int | None] = {}
    for n in nodes:
        strict = pdom[n] - {n}
        best = [d for d in strict if all(e == d or e in pdom[d] for e in strict)]
        if len(best) != 1:
            raise Unsupported(f"post-dominator of bb{n}")
        ipdom[n] = None if best[0] == exit_ else best[0]
    return ipdom


# ================================================================ tags and layouts


def publication_debug_span() -> str:
    """Bind the Debug formatter to its exact derive, distinct from thiserror's Display."""
    path = DRIVER_DIR + "traits.rs"
    source = (ROOT / path).read_text(encoding="utf-8")
    header = r"^#\[derive\((Debug), thiserror::Error\)\]\npub enum PublicationError \{$"
    matches = list(re.finditer(header, source, re.M))
    if len(matches) != 1:
        raise Unsupported(f"{path}: expected one reviewed PublicationError derive")
    match = matches[0]
    line = source.count("\n", 0, match.start()) + 1
    start = match.start(1) - match.start() + 1
    end = match.end(1) - match.start() + 1
    return f"{path}:{line}:{start}: {line}:{end}"


def debug_tags(fns: list[Fn], ty: str, span: str | None = None) -> dict[str, int]:
    """Variant tags from the derived Debug impl: switch value -> the name string it writes."""
    hits = [
        f
        for f in fns
        if f.name.endswith(">::fmt") and f.params and f.params[0][1] == f"&{ty}"
        and (span is None or f.name.endswith(f"<impl at {span}>::fmt"))
    ]
    if len(hits) != 1:
        raise Unsupported(f"Debug impl of {ty}: {len(hits)} candidates")
    fn = hits[0]
    term = parse_term(fn.blocks[0].term)
    if term.kind != "switch":
        raise Unsupported(f"Debug impl of {ty}: no entry switch")
    tags: dict[str, int] = {}
    for value, target in zip(term.values, term.targets):
        if value is None:
            continue
        names = [m[1] for row in fn.blocks[target].rows if (m := re.fullmatch(r'_\d+ = const "(\w+)";', row))]
        if not names or names[0] in tags:
            raise Unsupported(f"Debug impl of {ty}: arm {value}")
        tags[names[0]] = value
    if sorted(tags.values()) != list(range(len(tags))):
        raise Unsupported(f"Debug impl of {ty}: tags {sorted(tags.values())}")
    return tags


def aggregate_layout(fns: list[Fn], head: str) -> list[str]:
    """Field names of a struct from its unique named aggregate in the slice."""
    rows = [
        m[1]
        for f in fns
        for b in f.blocks.values()
        for row in b.rows
        if (m := re.fullmatch(rf"_\d+ = {re.escape(head)} \{{ (.+) \}};", row))
    ]
    layouts = {tuple(p.split(": ", 1)[0] for p in split_top(r)) for r in rows}
    if len(layouts) != 1:
        raise Unsupported(f"{head} aggregate: {len(layouts)} layouts")
    return list(layouts.pop())


def source_fields(path: str, head: str) -> list[str]:
    """Field names of `pub struct Name {` in declaration order (comments and attributes skipped)."""
    text = (ROOT / path).read_text()
    start = text.find(head)
    if start < 0 or text.find(head, start + 1) >= 0:
        raise Unsupported(f"{path}: {head}")
    body = text[start + len(head) : text.find("\n}", start)]
    body = re.sub(r"//[^\n]*", "", body)
    return re.findall(r"^\s*pub(?:\([\w ]+\))? (\w+):", body, re.M)


def camel(name: str) -> str:
    return name[0].lower() + name[1:]


# ================================================================ model kinds


# ExecDone variant -> modelled fields: (field index, expected Rust type or None for any)
DONE_FIELDS: dict[str, list[tuple[int, str | None]]] = {
    "Executed": [(0, f"std::result::Result<std::option::Option<iroha_sumeragi::api::ExecOutcome>, {PUBERR}>")],
    "Discarded": [],
    "Prepared": [(0, f"std::result::Result<std::option::Option<iroha_sumeragi::types::Hash32>, {PUBERR}>")],
    "Appended": [(0, "bool")],
    "Committed": [(0, f"std::result::Result<std::boxed::Box<iroha_sumeragi::types::AppliedConfig>, {PUBERR}>")],
    "ProposalAdmissionRecovered": [(0, f"std::result::Result<iroha_sumeragi::proposal_admission::ProposalAdmission, {PUBERR}>")],
    "ControlWitnessBuilt": [(0, None)],
    "ApplicationControlDriven": [(0, f"std::result::Result<std::option::Option<iroha_sumeragi::message::ApplicationControl>, {PUBERR}>")],
    "ApplicationControlReceived": [(3, f"std::result::Result<(), {PUBERR}>")],
    "Built": [(0, f"std::result::Result<std::option::Option<iroha_sumeragi::proposal_admission::BuiltPayload>, {PUBERR}>")],
    "Rejected": [],
}
OK_PAYLOAD = {"Committed": ("Nat", "Cfg"), "Prepared": ("Option Nat", "OptHash")}


@dataclass
class Ctor:
    rust: str
    tag: int
    lean: str
    fields: list[tuple[int, str]]  # (Rust field index, payload kind)


@dataclass
class Kind:
    lean: str
    ctors: list[Ctor]
    open_: bool = False  # Lean type has more constructors than listed (Event)


def build_kinds(tags: dict[str, dict[str, int]]) -> dict[str, Kind]:
    k: dict[str, Kind] = {}
    k["Running"] = Kind("Running", [Ctor(n, t, camel(n), []) for n, t in tags["Running"].items()])
    k["OptRunning"] = Kind("Option Running", [Ctor("None", 0, "none", []), Ctor("Some", 1, "some", [(0, "Running")])])
    k["CF:OptRunning"] = Kind("Option Running", [Ctor("Break", 1, "none", []), Ctor("Continue", 0, "some", [(0, "Running")])])
    k["PubError"] = Kind(
        "PubError",
        [Ctor(n, t, camel(n), [(0, "Owner")] if n == "RecoveryRefusal" else []) for n, t in tags["PublicationError"].items()],
    )
    done = []
    for n, t in tags["ExecDone"].items():
        if n not in DONE_FIELDS:
            raise Unsupported(f"ExecDone::{n} is not modelled")
        fields = [(i, "Bool" if ty == "bool" else f"Res:{n}") for i, ty in DONE_FIELDS[n]]
        done.append(Ctor(n, t, camel(n), fields))
        if any(ty != "bool" for _, ty in DONE_FIELDS[n]):
            lean, pk = OK_PAYLOAD.get(n, ("Unit", "Unit"))
            k[f"Res:{n}"] = Kind(
                f"Except PubError ({lean})", [Ctor("Ok", 0, "ok", [(0, pk)]), Ctor("Err", 1, "error", [(0, "PubError")])]
            )
    if set(DONE_FIELDS) != set(tags["ExecDone"]):
        raise Unsupported("ExecDone variants changed")
    k["Done"] = Kind("Done", done)
    k["Classified"] = Kind("Classified", [Ctor("Ok", 0, "refused", [(0, "Owner")]), Ctor("Err", 1, "normal", [(0, "Done")])])
    k["OptCommit"] = Kind("Option Commit", [Ctor("None", 0, "none", []), Ctor("Some", 1, "some", [(0, "Commit")])])
    k["CF:OptCommit"] = Kind("Option Commit", [Ctor("Break", 1, "none", []), Ctor("Continue", 0, "some", [(0, "Commit")])])
    k["Bool"] = Kind("Bool", [Ctor("false", 0, "false", []), Ctor("true", 1, "true", [])])
    ev = tags["Event"]
    k["Event"] = Kind(
        "Event",
        [
            Ctor("BlockApplied", ev["BlockApplied"], "blockApplied", [(0, "U64"), (1, "Hash"), (2, "Header"), (3, "Cfg")]),
            Ctor("PublicationRecoveryRequired", ev["PublicationRecoveryRequired"], "recovery", [(0, "U64")]),
        ],
        open_=True,
    )
    k["OptEvent"] = Kind("Option Event", [Ctor("None", 0, "none", []), Ctor("Some", 1, "some", [(0, "Event")])])
    return k


# ================================================================ effects


@dataclass(frozen=True)
class Effect:
    owner: str  # exec | kernel | kexec (an ExecSched field reached through Kernel.exec)
    field: int
    op: str  # write | push | take | ba | push_back | pop_front | extend | ...


class Analysis:
    """Direct and transitive effects of driver bodies on ExecSched and Kernel fields."""

    def __init__(self, fns: list[Fn], exec_layout: list[str], kernel_layout: list[str]):
        self.fns = fns
        self.ef = {n: i for i, n in enumerate(exec_layout)}
        self.kf = {n: i for i, n in enumerate(kernel_layout)}
        self.memo: dict[str, frozenset] = {}
        self.ba_sites = [
            (f, n)
            for f in fns
            for n, b in f.blocks.items()
            for row in b.rows
            if re.search(r"= (?:iroha_sumeragi::api::Event::)?BlockApplied \{", row)
        ]
        self.event_pushes: list[tuple[str, int, str]] = []

    def resolve(self, func: str, first: str) -> Fn:
        m = re.fullmatch(r"(?:ExecSched|driver::Kernel|Kernel)::(\w+)", func)
        if not m:
            raise Unsupported(f"{first} passed to {func}")
        shared = first.replace("&mut ", "&", 1)
        hits = [f for f in self.fns if f.name.endswith(f">::{m[1]}") and f.params and f.params[0][1] in (first, shared)]
        if len(hits) != 1:
            raise Unsupported(f"callee {func}: {len(hits)} bodies")
        return hits[0]

    def owner(self, fn: Fn) -> str | None:
        ty = fn.params[0][1] if fn.params else ""
        if ty == f"&mut {EXEC}":
            return "exec"
        if ty == f"&mut {KERNEL}":
            return "kernel"
        return None  # a shared receiver cannot write (ExecSched and Kernel have no interior mutability)

    def effect(self, owner: str, path: list[int], op: str) -> Effect:
        if owner == "kernel" and path and path[0] == self.kf["exec"]:
            if len(path) == 1:
                raise Unsupported("whole ExecSched written through Kernel")
            return Effect("kexec", path[1], op)
        return Effect(owner, path[0], op)

    def direct(self, fn: Fn, blocks) -> tuple[set[Effect], list[tuple[Fn, str]]]:
        """Direct effects of `blocks` and the driver callees reached with a self or exec reference."""
        owner = self.owner(fn)
        out: set[Effect] = set()
        callees: list[tuple[Fn, str]] = []
        if owner is None:
            return out, callees
        refs: dict[int, list[int]] = {}
        selfs = {1}
        execs: set[int] = set()
        carriers: set[int] = set()
        closures: dict[int, list[int]] = {}
        defs = {}
        for b in fn.blocks.values():
            for row in b.rows:
                if m := re.fullmatch(r"_(\d+) = (.+);", row):
                    defs.setdefault(int(m[1]), []).append(m[2])
        for n in blocks:
            b = fn.blocks[n]
            for row in b.rows:
                if "&raw mut" in row:
                    raise Unsupported(f"raw mutable borrow in {fn.short()}")
                m = re.fullmatch(r"(.+?) = (.+);", row)
                if not m:
                    raise Unsupported(f"{fn.short()} statement {row[:80]}")
                dest, rhs = m[1], m[2]
                if bm := re.fullmatch(r"&mut (.+)", rhs):
                    place = parse_place(bm[1])
                    path = self_path(place, 1)
                    if path == []:
                        selfs.add(root(parse_place(dest)))
                    elif path:
                        refs[root(parse_place(dest))] = path
                        if owner == "kernel" and path == [self.kf["exec"]]:
                            execs.add(root(parse_place(dest)))
                    elif root(place) in refs:
                        refs[root(parse_place(dest))] = refs[root(place)]
                elif am := re.fullmatch(r"(?:copy|move) _(\d+)", rhs):
                    src = int(am[1])
                    d = parse_place(dest)
                    if d[0] == "local":
                        for group in (selfs, execs, carriers):
                            if src in group:
                                group.add(d[1])
                        if src in refs:
                            refs[d[1]] = refs[src]
                else:
                    used = {int(x) for x in re.findall(r"(?:move|copy) _(\d+)\b", rhs)}
                    sensitive = {l for l, p in refs.items() if self.sensitive(owner, p)}
                    if used & (selfs | execs | carriers | sensitive) and not rhs.startswith("discriminant"):
                        d = parse_place(dest)
                        if d[0] == "local":
                            carriers.add(d[1])
                            if rhs.startswith("{closure@"):
                                closures[d[1]] = sorted(used)
                dplace = parse_place(dest)
                path = self_path(dplace, 1)
                if path:
                    out.add(self.effect(owner, path, "write"))
                elif dplace[0] != "local" and root(dplace) in refs:
                    out.add(self.effect(owner, refs[root(dplace)], "write"))
                elif dplace[0] != "local" and root(dplace) in selfs | execs:
                    raise Unsupported(f"{fn.short()}: write through self {row[:80]}")
            t = parse_term(b.term)
            if t.kind == "drop":
                place = parse_place(t.op)
                if self_path(place, 1):
                    pass  # dropping a field in place is followed by its reassignment
                continue
            if t.kind != "call":
                continue
            locs = []
            for a in t.args:
                am = re.fullmatch(r"(?:move|copy) _(\d+)", a)
                locs.append(int(am[1]) if am else None)
            for pos, l in enumerate(locs):
                if l is None:
                    continue
                if l in selfs:
                    if pos != 0:
                        raise Unsupported(f"{fn.short()}: self passed at position {pos} to {t.func}")
                    callees.append((self.resolve(t.func, fn.params[0][1]), owner))
                elif l in execs:
                    if pos != 0:
                        raise Unsupported(f"{fn.short()}: exec passed at position {pos} to {t.func}")
                    callees.append((self.resolve(t.func, f"&mut {EXEC}"), "kexec"))
                elif l in refs:
                    op = collection_op(t.func)
                    path = refs[l]
                    if owner == "exec" and path[0] == self.ef["events"] and op == "push":
                        op = self.push_kind(fn, defs, locs[1], n)
                    if owner == "kernel" and len(path) > 1 and path[0] == self.kf["exec"] and path[1] == self.ef["events"]:
                        raise Unsupported(f"{fn.short()}: Kernel touches exec.events directly")
                    out.add(self.effect(owner, path, op))
                elif l in closures:
                    # a closure capturing references runs within this borrow: charge its captures here
                    for c in closures[l]:
                        if c in selfs or c in execs or (c in carriers and c not in refs):
                            raise Unsupported(f"{fn.short()} bb{n}: a closure capturing self reaches {t.func}")
                        if c in refs:
                            out.add(self.effect(owner, refs[c], "closure"))
                elif l in carriers:
                    raise Unsupported(f"{fn.short()} bb{n}: a value carrying self reaches {t.func}")
            sensitive = {l for l, p in refs.items() if self.sensitive(owner, p)}
            if (dm := re.fullmatch(r"_(\d+)", t.dest)) and any(l in selfs | execs | sensitive for l in locs if l is not None):
                if t.func.endswith(("::deref", "::deref_mut", "::as_mut", "::as_ref", "::index_mut", "::iter_mut", "::get_mut", "::front_mut", "::back_mut", "::last_mut", "::first_mut")):
                    carriers.add(int(dm[1]))
        return out, callees

    def sensitive(self, owner: str, path: list[int]) -> bool:
        """Fields whose references must not escape into opaque values."""
        exec_fields = {self.ef[n] for n in MODELED}
        if owner == "exec":
            return path[0] in exec_fields
        if path[0] == self.kf["local"]:
            return True
        return path[0] == self.kf["exec"] and (len(path) == 1 or path[1] in exec_fields)

    def push_kind(self, fn: Fn, defs, arg: int | None, n: int) -> str:
        rows = defs.get(arg or -1, [])
        if len(rows) != 1:
            raise Unsupported(f"{fn.short()} bb{n}: pushed event has {len(rows)} definitions")
        m = re.fullmatch(r"(?:iroha_sumeragi::api::)?(?:Event::)?(\w+)(?: \{.*\})?", rows[0])
        if not m or m[1][0].islower():
            raise Unsupported(f"{fn.short()} bb{n}: pushed event is not an Event aggregate: {rows[0][:80]}")
        self.event_pushes.append((fn.short(), n, m[1]))
        return "ba" if m[1] == "BlockApplied" else "push"

    def writes(self, fn: Fn) -> frozenset:
        if fn.name in self.memo:
            return self.memo[fn.name]
        self.memo[fn.name] = frozenset()  # recursion guard
        out, callees = self.direct(fn, [n for n, b in fn.blocks.items() if not b.cleanup])
        for callee, via in callees:
            for e in self.writes(callee):
                if via == "kexec":
                    if e.owner != "exec":
                        raise Unsupported(f"{callee.short()} effect {e}")
                    out.add(Effect("kexec", e.field, e.op))
                else:
                    out.add(e)
        result = frozenset(out)
        self.memo[fn.name] = result
        return result

    def region(self, fn: Fn, blocks) -> frozenset:
        out, callees = self.direct(fn, sorted(blocks))
        for callee, via in callees:
            for e in self.writes(callee):
                out.add(Effect("kexec", e.field, e.op) if via == "kexec" else e)
        return frozenset(out)


def collection_op(func: str) -> str:
    m = re.search(r"::(\w+)(?:::<.*>)?$", func)
    return m[1] if m else func


# ================================================================ symbolic values


@dataclass(frozen=True)
class Sym:
    tag: str  # self | fref | lref | val | const | opaque | tuple | boxptr | disc | down | iter | tainted
    a: object = None
    b: object = None


OPAQUE = Sym("opaque")
TAINTED = Sym("tainted")


@dataclass
class State:
    env: dict[int, Sym]
    fields: dict[str, str]
    known: dict[str, tuple[str, list[str]]]
    visited: frozenset
    fresh: list[int]
    ret: str | None = None

    def copy(self) -> "State":
        return State(dict(self.env), dict(self.fields), dict(self.known), self.visited, self.fresh, self.ret)

    def name(self, base: str = "x") -> str:
        self.fresh[0] += 1
        return f"{base}{self.fresh[0]}"


STRUCTS: dict[str, dict[int, tuple[str, str, str]]] = {}


class Walker:
    """Path walk of one MIR body; returns a Lean term."""

    def __init__(self, an: Analysis, fn: Fn, kinds: dict[str, Kind], profile: str, finish):
        self.an, self.fn, self.k, self.profile, self.finish_ = an, fn, kinds, profile, finish
        self.cfg = normal_cfg(fn)
        self.ipdom = postdominators(self.cfg)
        self.ef, self.kf = an.ef, an.kf
        self.modeled = {an.ef[n]: n for n in MODELED}
        self.stage_mode = "stage" in MODELED
        self.walk_all = False
        self.cur = 0
        self.sites: list[tuple[int, str]] = []
        self.loop_header: int | None = None
        self.loop_call = None
        self.in_body = False

    # -- values -------------------------------------------------------------

    def operand(self, st: State, text: str) -> Sym:
        text = text.strip()
        if m := re.fullmatch(r"(?:move|copy) (.+)", text):
            return self.read(st, parse_place(m[1]))
        if m := re.fullmatch(r"const (true|false)", text):
            return Sym("const", m[1] == "true")
        if m := re.fullmatch(r"const (\d+)_(?:u\d+|usize)", text):
            return Sym("const", int(m[1]))
        if m := re.fullmatch(r"const std::option::Option::<.+>::None", text):
            return Sym("val", "none", "None")
        if text.startswith("const "):
            return OPAQUE
        raise Unsupported(f"operand {text[:80]}")

    def field_sym(self, st: State, path: list[int]) -> Sym:
        if self.profile == "exec" and path and path[0] in self.modeled:
            name = self.modeled[path[0]]
            if len(path) > 1:
                return OPAQUE
            kind = {"running": "OptRunning", "commits": "Commits", "applied": "U64", "halted": "OptHalt", "events": "Events",
                    "stage": "Stage", "appended": "Bool"}[name]
            return Sym("val", st.fields[name], kind)
        return OPAQUE

    def read(self, st: State, place) -> Sym:
        path = self_path(place, 1) if st.env.get(1, OPAQUE).tag == "self" else None
        if path:
            return self.field_sym(st, path)
        if place[0] == "local":
            return st.env.get(place[1], OPAQUE)
        if place[0] == "deref":
            inner = self.read(st, place[1])
            if inner.tag == "lref":
                return st.env.get(inner.a, OPAQUE)
            if inner.tag == "fref":
                return self.field_sym(st, inner.a)
            if inner.tag in ("val", "self"):
                return inner
            if inner.tag == "boxptr":
                return inner.a
            return OPAQUE
        if place[0] == "down":
            return Sym("down", self.read(st, place[1]), place[2])
        base = self.read(st, place[1])
        k, ty = place[2], place[3]
        if base.tag == "tuple":
            return base.a[k]
        if base.tag == "down":
            return self.project(st, base.a, base.b, k, ty)
        if base.tag == "val" and base.b in STRUCTS:
            entry = STRUCTS[base.b].get(k)
            if entry is None:
                return OPAQUE
            name, kind, rust = entry
            if rust != ty:
                raise Unsupported(f"{base.b}.{k} has type {ty}, expected {rust}")
            if name.startswith("@"):
                return Sym("val", f"({name[1:]} {base.a})", kind)
            return Sym("val", f"{base.a}.{name}", kind)
        return OPAQUE

    def project(self, st: State, base: Sym, variant: str, k: int, ty: str) -> Sym:
        if base.tag != "val" or base.b not in self.k:
            return OPAQUE
        kind = self.k[base.b]
        ctor = next((c for c in kind.ctors if c.rust == variant), None)
        known = st.known.get(base.a)
        if ctor is None:
            if kind.open_:
                return OPAQUE
            raise Unsupported(f"{variant} is not a variant of {kind.lean}")
        if known is None or known[0] != ctor.lean:
            raise Unsupported(f"projection {variant}.{k} of {base.a} outside its branch")
        for pos, (index, pk) in enumerate(ctor.fields):
            if index == k:
                if base.b == "Done":
                    expected = dict(DONE_FIELDS[variant]).get(k)
                    if expected is not None and expected != ty:
                        raise Unsupported(f"ExecDone::{variant}.{k} has type {ty}")
                return Sym("val", known[1][pos], pk)
        return OPAQUE

    def sensitive(self, v: Sym) -> bool:
        if v.tag != "fref":
            return False
        if self.profile == "exec":
            return v.a[0] in self.modeled
        if self.profile == "kernel":
            return self.an.sensitive("kernel", list(v.a))
        return True

    def taint(self, items) -> Sym:
        for v in items:
            if v.tag in ("self", "tainted") or (v.b and self.sensitive(v)):
                return TAINTED
        return OPAQUE

    def rvalue(self, st: State, rhs: str) -> Sym:
        if m := re.fullmatch(r"&(mut |raw const )?(.+)", rhs):
            place = parse_place(m[2])
            path = self_path(place, 1) if st.env.get(1, OPAQUE).tag == "self" else None
            if path == []:
                return Sym("self")
            if path:
                return Sym("fref", tuple(path), bool(m[1]))
            if place[0] == "local":
                return Sym("lref", place[1])
            inner = self.read(st, place)
            return inner if inner.tag == "val" else (TAINTED if inner.tag == "tainted" else OPAQUE)
        if m := re.fullmatch(r"(?:copy|move) (_\d+|\(.+\)) as .+ \((\w+)\)", rhs):
            place = parse_place(m[1])
            if m[2] == "BoxDerefTransmute" and place[0] == "field" and place[2] == 0 and place[3].startswith("std::ptr::Unique<"):
                inner = self.read(st, place[1])  # the Box itself
                if inner.tag == "val":
                    return Sym("boxptr", inner)
            return OPAQUE
        if m := re.fullmatch(r"discriminant\((.+)\)", rhs):
            return Sym("disc", self.read(st, parse_place(m[1])))
        if re.fullmatch(r"(?:move|copy) (?:_\d+|\(.+\))|const .+", rhs):
            return self.operand(st, rhs)
        if re.fullmatch(r"(?:Sub|Add|BitAnd|BitOr|BitXor|Eq|Ne|Lt|Le|Gt|Ge|Mul|Not|Neg|Shl|Shr|AddWithOverflow|SubWithOverflow|MulWithOverflow|PtrMetadata|Offset)\(.*\)", rhs):
            return OPAQUE
        if m := re.fullmatch(r"\((.*)\)", rhs):
            parts = [p for p in split_top(m[1]) if p]
            return Sym("tuple", tuple(self.operand(st, p) for p in parts))
        if m := re.fullmatch(r"\[(.*)\]", rhs):
            return self.taint([self.operand(st, p) for p in split_top(m[1])])
        if re.fullmatch(r"std::option::Option::<.+>::None", rhs):
            return Sym("val", "none", "None")
        if m := re.fullmatch(r"std::option::Option::<(.+)>::Some\((.+)\)", rhs):
            inner = self.operand(st, m[2])
            if inner.tag == "val":
                return Sym("val", f"(some {inner.a})", "Some")
            return self.taint([inner])
        if m := re.fullmatch(r"(?:iroha_sumeragi::api::Event::)?BlockApplied \{ (.+) \}", rhs):
            fields = dict(p.split(": ", 1) for p in split_top(m[1]))
            if list(fields) != ["height", "block_hash", "header", "config"]:
                raise Unsupported(f"BlockApplied fields {list(fields)}")
            vals = [self.operand(st, fields[f]) for f in fields]
            for v, want in zip(vals, ("U64", "Hash", "Header", "Cfg")):
                if v.tag != "val" or v.b != want:
                    raise Unsupported(f"BlockApplied operand {v} is not a tracked {want}")
            return Sym("val", "(.blockApplied " + " ".join(v.a for v in vals) + ")", "Event")
        if m := re.fullmatch(r"exec::Commit \{ block: (.+), qc: (.+) \}", rhs):
            body, qc = self.operand(st, m[1]), self.operand(st, m[2])
            if body.tag != "val" or qc.tag != "val":
                raise Unsupported("Commit aggregate of untracked values")
            return Sym("val", f"({{ block := {body.a}, qc := {qc.a} }} : Commit)", "Commit")
        if m := re.fullmatch(r"std::result::Result::<execution_attempt::ExecutionDeferred, ExecDone>::(Ok|Err)\((.+)\)", rhs):
            v = self.operand(st, m[2])
            want = "Owner" if m[1] == "Ok" else "Done"
            if v.tag != "val" or v.b != want:
                raise Unsupported(f"into_recovery_refusal result of {v}")
            return Sym("val", f"(.{'refused' if m[1] == 'Ok' else 'normal'} {v.a})", "Classified")
        if m := re.fullmatch(r"ExecSched \{ (.+) \}", rhs):
            fields = dict(p.split(": ", 1) for p in split_top(m[1]))
            got = {}
            for name in MODELED:
                v = self.operand(st, fields[name])
                if self.stage_mode and v.tag == "const" and isinstance(v.a, bool):
                    v = Sym("val", "true" if v.a else "false", "Bool")
                if v.tag != "val":
                    raise Unsupported(f"ExecSched::new initialises {name} with an untracked value")
                got[name] = v.a
            return Sym("val", got, "Sched")
        if self.stage_mode:
            v = self.stage_rvalue(st, rhs)
            if v is not None:
                return v
        if m := re.fullmatch(r"(?:[\w:<>, ]+?|\{closure@[^}]*\}) \{ (.*) \}", rhs):
            return self.taint([self.operand(st, p.split(": ", 1)[1]) for p in split_top(m[1])])
        if m := re.fullmatch(r"[\w:<>]+\((.*)\)", rhs):
            return self.taint([self.operand(st, p) for p in split_top(m[1])])
        if re.fullmatch(r"[\w:<>]+::\w+", rhs):
            return OPAQUE
        raise Unsupported(f"rvalue {rhs[:100]}")

    def stage_rvalue(self, st: State, rhs: str) -> Sym | None:
        """Values the commit-stage program tracks in addition to the queue program."""
        if m := re.fullmatch(r"(?:sumeragi::driver::)?exec::(Stage|Running)::(\w+)", rhs):
            kind = self.k[m[1]]
            ctor = next((c for c in kind.ctors if c.rust == m[2]), None)
            if ctor is None or ctor.fields:
                raise Unsupported(f"{m[1]}::{m[2]} is not a unit variant")
            return Sym("val", f".{ctor.lean}", m[1])
        if m := re.fullmatch(r"ExecOp::(\w+)\((.+)\)", rhs):
            if m[1] not in STAGE_OPS:
                return None
            v = self.operand(st, m[2])
            if v.tag != "val" or v.b != "Commit":
                raise Unsupported(f"ExecOp::{m[1]} of an untracked commit")
            return Sym("val", f"(.{camel(m[1])} {v.a})", "Op")
        return None

    def assign(self, st: State, row: str) -> None:
        m = re.fullmatch(r"(.+?) = (.+);", row)
        if not m:
            raise Unsupported(f"statement {row[:100]}")
        value = self.rvalue(st, m[2])
        place = parse_place(m[1])
        if place[0] == "local":
            st.env[place[1]] = value
            return
        path = self_path(place, 1)
        if path is not None and st.env.get(1, OPAQUE).tag == "self":
            if self.profile == "exec" and path[0] in self.modeled:
                if self.stage_mode and len(path) == 1 and self.modeled[path[0]] == "halted" and value.tag != "val":
                    st.fields["halted"] = f"(o.halted {self.cur})"
                    self.sites.append((self.cur, "halted"))
                    return
                if self.stage_mode and value.tag == "const" and isinstance(value.a, bool):
                    value = Sym("val", "true" if value.a else "false", "Bool")
                if len(path) != 1 or value.tag != "val":
                    raise Unsupported(f"untracked write of {self.modeled[path[0]]}: {row[:100]}")
                st.fields[self.modeled[path[0]]] = value.a
            elif self.profile == "kernel" and path[0] in (self.kf["local"], self.kf["exec"]):
                raise Unsupported(f"direct write of Kernel field {path}")
            return
        r = st.env.get(root(place), OPAQUE)
        if r.tag in ("self", "tainted") or (r.tag == "fref" and (self.profile != "exec" or r.a[0] in self.modeled)):
            raise Unsupported(f"write through a tracked reference: {row[:80]}")

    # -- walk -----------------------------------------------------------------

    def walk(self, bb: int, st: State) -> str:
        if bb == self.loop_header and (not self.in_body or bb in st.visited):
            return self.loop_call(st)
        if bb in st.visited:
            raise Unsupported(f"{self.fn.short()}: loop at bb{bb} on a tracked path")
        st.visited = st.visited | {bb}
        block = self.fn.blocks[bb]
        if block.cleanup:
            raise Unsupported(f"cleanup block bb{bb} on a normal path")
        self.cur = bb
        for row in block.rows:
            self.assign(st, row)
        t = parse_term(block.term)
        if t.kind in ("goto", "drop", "assert"):
            return self.walk(t.targets[0], st)
        if t.kind == "return":
            return self.finish_(self, st)
        if t.kind == "abort":
            return "none"
        if t.kind == "call":
            return self.call(bb, st, t)
        return self.switch(bb, st, t)

    def switch(self, bb: int, st: State, t: Term) -> str:
        scrut = self.operand(st, t.op)
        arms = list(zip(t.values, t.targets))
        other = next((tg for vl, tg in arms if vl is None), None)
        table = {vl: tg for vl, tg in arms if vl is not None}
        if scrut.tag == "const":
            return self.walk(table.get(int(scrut.a), other), st)
        if scrut.tag == "val" and scrut.b == "Bool":
            return self.branches(bb, st, scrut.a, self.k["Bool"], {0: table[0], 1: table.get(1, other)}, None)
        if scrut.tag == "disc" and scrut.a.tag == "val" and scrut.a.b in self.k:
            return self.branches(bb, st, scrut.a.a, self.k[scrut.a.b], table, other)
        return self.region(bb, st)

    def branches(self, bb, st: State, expr: str, kind: Kind, table, other) -> str:
        known = st.known.get(expr)
        if known is not None:
            ctor = next((c for c in kind.ctors if c.lean == known[0]), None)
            if ctor is None:
                raise Unsupported(f"{expr} known as {known[0]} in {kind.lean}")
            return self.walk(table.get(ctor.tag, other), st)
        tags = {c.tag for c in kind.ctors}
        if set(table) - tags:
            raise Unsupported(f"bb{bb}: switch values {sorted(set(table) - tags)} outside {kind.lean}")
        lines = []
        for ctor in kind.ctors:
            target = table.get(ctor.tag, other)
            if target is None:
                raise Unsupported(f"bb{bb}: switch on {kind.lean} misses {ctor.rust}")
            child = st.copy()
            names = [child.name() for _ in ctor.fields]
            child.known[expr] = (ctor.lean, names)
            lines.append(f"| .{ctor.lean}{''.join(' ' + n for n in names)} => {self.arm(target, child)}")
        if kind.open_:
            if other is None:
                raise Unsupported(f"bb{bb}: open switch without otherwise")
            lines.append(f"| _ => {self.arm(other, st.copy())}")
        return f"(match {expr} with\n" + "\n".join(lines) + ")"

    def arm(self, target: int, st: State) -> str:
        if self.profile != "exec" or self.walk_all:
            return self.walk(target, st)
        region = reach(self.cfg, target)
        effects = self.effects(region)
        if self.tracked(effects) or self.running_only(effects):
            return self.walk(target, st)
        return self.frame(target, st, region, effects)

    def running_only(self, effects) -> bool:
        """Stage mode walks arms that touch only `running` (the restore of a mismatched answer)."""
        touched = {self.modeled[e.field] for e in effects if e.owner == "exec" and e.field in self.modeled}
        return self.stage_mode and touched == {"running"}

    def effects(self, region) -> frozenset:
        out = set(self.an.region(self.fn, region))
        for f, n in self.an.ba_sites:
            if f is self.fn and n in region:
                out.add(Effect("exec", self.ef["events"], "ba"))
        return frozenset(out)

    def tracked(self, effects) -> bool:
        return any(
            (e.owner == "exec" and e.field in (self.ef["commits"], self.ef["applied"]))
            or e.op == "ba"
            or (e.owner == "exec" and e.field == self.ef["events"] and e.op != "push")
            or (e.owner == "kexec" and e.field in (self.ef["commits"], self.ef["applied"], self.ef["events"]))
            or (e.owner == "kernel" and e.field in (self.kf["local"], self.kf["exec"]))
            or (self.stage_mode and e.owner == "exec" and self.modeled.get(e.field) in ("stage", "appended"))
            for e in effects
        )

    def apply(self, site: int, st: State, effects) -> None:
        """Oracle updates of a summarised region on the modelled fields it may touch."""
        touched = sorted({e.field for e in effects if e.owner == "exec" and e.field in self.modeled})
        for f in touched:
            name = self.modeled[f]
            ops = {e.op for e in effects if e.owner == "exec" and e.field == f}
            if name == "events":
                if not ops <= {"push"}:
                    raise Unsupported(f"region bb{site} uses events by {sorted(ops)}")
                st.fields["events"] = f"({st.fields['events']} ++ (o.quiet {site}).map Quiet.event)"
            elif name in ("running", "halted"):
                st.fields[name] = f"(o.{name} {site})"
            else:
                raise Unsupported(f"region bb{site} writes {name}")
        if any(e.owner in ("kernel", "kexec") for e in effects) and self.profile == "exec":
            raise Unsupported(f"region bb{site}: Kernel effect inside ExecSched")
        if touched:
            self.sites.append((site, ",".join(self.modeled[f] for f in touched)))

    def sets_return(self, region) -> bool:
        for n in region:
            b = self.fn.blocks[n]
            if any(r.startswith("_0 = ") for r in b.rows) or parse_term(b.term).dest == "_0":
                return True
        return False

    def frame(self, site: int, st: State, region, effects) -> str:
        st = st.copy()
        self.apply(site, st, effects)
        if self.sets_return(region) or st.ret is None and "_0" not in str(st.env.get(0)):
            st.ret = f"(o.ret {site})"
            st.env[0] = OPAQUE
        return self.finish_(self, st)

    def region(self, bb: int, st: State) -> str:
        join = self.ipdom[bb]
        stop = {join} if join is not None else set()
        region = {bb}
        for s in self.cfg[bb]:
            region |= reach(self.cfg, s, stop)
        effects = self.effects(region)
        if self.tracked(effects):
            raise Unsupported(f"{self.fn.short()}: untracked switch at bb{bb} guards tracked state")
        if join is None:
            if self.profile != "exec":
                raise Unsupported(f"{self.fn.short()}: untracked switch at bb{bb} reaches the exit")
            return self.frame(bb, st, region, effects)
        st = st.copy()
        if self.profile == "exec":
            self.apply(bb, st, effects)
        for n in region:
            b = self.fn.blocks[n]
            dests = [r.split(" = ", 1)[0] for r in b.rows] + ([parse_term(b.term).dest] if parse_term(b.term).dest else [])
            for d in dests:
                if re.fullmatch(r"_\d+", d):
                    if d == "_0":
                        raise Unsupported(f"untracked region at bb{bb} sets the return value")
                    st.env[int(d[1:])] = OPAQUE
        st.visited = st.visited | region
        return self.walk(join, st)

    # -- calls ------------------------------------------------------------------

    def call(self, bb: int, st: State, t: Term) -> str:
        if not t.targets:
            return "none"
        args = [self.operand(st, a) for a in t.args]
        dest = parse_place(t.dest)
        if dest[0] != "local":
            raise Unsupported(f"call result into {t.dest}")
        nxt, f = t.targets[0], t.func

        def cont(child: State, value: Sym) -> str:
            child.env[dest[1]] = value
            return self.walk(nxt, child)

        if args and args[0].tag == "fref":
            path = args[0].a
            if self.profile == "exec" and path[0] in self.modeled:
                return self.field_call(bb, st, t, self.modeled[path[0]], args, cont)
            if self.profile == "kernel" and path[0] == self.kf["local"]:
                return self.local_call(bb, st, t, args, cont)
            if self.profile == "kernel" and path[0] == self.kf["exec"]:
                return self.exec_call(bb, st, t, args, cont)
        if re.fullmatch(r"<std::option::Option<.+> as Try>::branch", f):
            v = args[0]
            if v.tag == "val" and v.b in ("OptCommit", "OptRunning"):
                return cont(st, Sym("val", v.a, "CF:" + v.b))
            return cont(st, OPAQUE)
        if self.stage_mode and re.fullmatch(r"<std::option::Option<ExecOp> as FromResidual<.+>>::from_residual", f):
            if args[0].tag == "val" and args[0].a == "none":
                return cont(st, Sym("val", "none", "None"))
            raise Unsupported(f"from_residual of {args[0]}")
        if self.stage_mode and f == "std::option::Option::<&std::sync::Arc<exec::Commit>>::cloned":
            if args[0].tag != "val" or args[0].b != "OptCommit":
                raise Unsupported("cloned of an untracked commit reference")
            return cont(st, args[0])
        if self.stage_mode and f == "<iroha_sumeragi::types::Hash32 as PartialEq>::eq":
            a, b = (self.read(st, ("deref", parse_place(x.split(" ", 1)[1]))) for x in t.args)
            if a.tag == "val" and b.tag == "val" and a.b == b.b == "Hash":
                return cont(st, Sym("val", f"(decide ({a.a} = {b.a}))", "Bool"))
            return cont(st, OPAQUE)
        if re.fullmatch(r"<std::option::Option<u64> as FromResidual<.+>>::from_residual", f):
            if args[0].tag == "val" and args[0].a == "none":
                return cont(st, Sym("val", "none", "None"))
            raise Unsupported(f"from_residual of {args[0]}")
        if f == "<std::sync::Arc<exec::Commit> as Deref>::deref":
            return cont(st, args[0] if args[0].tag == "val" else self.read(st, ("deref", parse_place(t.args[0].split(" ", 1)[1]))))
        if f == "iroha_sumeragi::availability::AvailableBody::header":
            v = args[0]
            return cont(st, Sym("val", f"{v.a}.header", "Header") if v.tag == "val" and v.b == "Body" else OPAQUE)
        if f in (
            "<iroha_sumeragi::message::BlockHeader as Clone>::clone",
            "Box::<iroha_sumeragi::message::BlockHeader>::new",
            "std::sync::Arc::<exec::Commit>::new",
        ):
            return cont(st, args[0] if args[0].tag == "val" else OPAQUE)
        if f == "ExecDone::into_recovery_refusal":
            v = args[0]
            if v.tag != "val" or v.b != "Done":
                raise Unsupported("into_recovery_refusal of an untracked completion")
            return cont(st, Sym("val", f"(intoRecoveryRefusal {v.a})", "Classified"))
        if re.fullmatch(r"std::option::Option::<.+>::expect", f) and args[0].tag == "val" and args[0].b in ("OptCommit", "OptRunning"):
            known = st.known.get(args[0].a)
            if known is None:
                raise Unsupported(f"expect of {args[0].a} outside a match")
            if known[0] == "none":
                return "none"
            return cont(st, Sym("val", known[1][0], args[0].b[3:]))
        if f in ("std::collections::VecDeque::<std::sync::Arc<exec::Commit>>::new", "std::vec::Vec::<iroha_sumeragi::api::Event>::new"):
            return cont(st, Sym("val", "[]", "List"))
        if f == "std::collections::VecDeque::<iroha_sumeragi::api::Event>::new":
            return cont(st, Sym("val", "[]", "List"))
        if f == "<std::vec::Vec<iroha_sumeragi::api::Event> as IntoIterator>::into_iter" and args[0].tag == "val":
            return cont(st, Sym("iter", args[0].a))
        if f == "<std::vec::IntoIter<iroha_sumeragi::api::Event> as Iterator>::next" and args[0].tag == "lref":
            it = st.env.get(args[0].a, OPAQUE)
            if it.tag != "iter":
                raise Unsupported("next of an untracked iterator")
            lines = []
            for ctor in self.k["OptEvent"].ctors:
                child = st.copy()
                if ctor.lean == "none":
                    expr = f"none_{bb}"
                    child.known[expr] = ("none", [])
                    lines.append(f"| [] => {cont(child, Sym('val', expr, 'OptEvent'))}")
                else:
                    x, rest = child.name("e"), child.name("rest")
                    expr = f"some_{bb}"
                    child.known[expr] = ("some", [x])
                    child.env[args[0].a] = Sym("iter", rest)
                    lines.append(f"| {x} :: {rest} => {cont(child, Sym('val', expr, 'OptEvent'))}")
            return f"(match {it.a} with\n" + "\n".join(lines) + ")"
        if self.profile == "kernel" and f == "driver::Kernel::route" and args and args[0].tag == "self":
            return cont(st, self.route(bb, st))
        if any(a.tag == "self" for a in args):
            if self.profile != "exec":
                raise Unsupported(f"self call {f} in {self.profile}")
            callee = self.an.resolve(f, self.fn.params[0][1])
            effects = self.an.writes(callee)
            if self.tracked(effects):
                raise Unsupported(f"callee {f} writes tracked state")
            self.apply(bb, st, effects)
            return cont(st, OPAQUE)
        if any(a.tag == "tainted" for a in args):
            raise Unsupported(f"{self.fn.short()} bb{bb}: tracked state reaches {f}")
        if any(a.tag == "fref" and a.b and self.profile == "exec" and a.a[0] in self.modeled for a in args):
            raise Unsupported(f"{self.fn.short()} bb{bb}: a mutable tracked field reaches {f}")
        if any(a.tag == "fref" and self.profile == "kernel" and a.a[0] in (self.kf["local"], self.kf["exec"]) for a in args):
            raise Unsupported(f"{self.fn.short()} bb{bb}: a Kernel field reaches {f}")
        return cont(st, OPAQUE)

    def field_call(self, bb, st: State, t: Term, name: str, args, cont) -> str:
        f, op, cur = t.func, collection_op(t.func), st.fields[name]
        if name == "running" and f == "std::option::Option::<exec::Running>::take":
            st.fields["running"] = "none"
            return self.eager(st, cur, self.k["OptRunning"], "OptRunning", cont)
        if name == "commits" and op == "pop_front" and f.startswith("std::collections::VecDeque::<std::sync::Arc<exec::Commit>>::"):
            lines = []
            child = st.copy()
            child.fields["commits"] = "[]"
            child.known[f"pop_{bb}"] = ("none", [])
            lines.append(f"| [] => {cont(child, Sym('val', f'pop_{bb}', 'OptCommit'))}")
            child = st.copy()
            c, rest = child.name("c"), child.name("rest")
            child.fields["commits"] = rest
            child.known[f"pop_{bb}"] = ("some", [c])
            lines.append(f"| {c} :: {rest} => {cont(child, Sym('val', f'pop_{bb}', 'OptCommit'))}")
            return f"(match {cur} with\n" + "\n".join(lines) + ")"
        if name == "commits" and op == "push_back":
            v = args[1]
            if v.tag != "val" or v.b != "Commit":
                raise Unsupported("push_back of an untracked commit")
            st.fields["commits"] = f"({cur} ++ [{v.a}])"
            return cont(st, OPAQUE)
        if name == "events" and op == "push" and f == "std::vec::Vec::<iroha_sumeragi::api::Event>::push":
            v = args[1]
            if v.tag != "val" or v.b != "Event":
                raise Unsupported(f"bb{bb}: push of an untracked event")
            st.fields["events"] = f"({cur} ++ [{v.a}])"
            return cont(st, OPAQUE)
        if name == "events" and f == "std::mem::take::<std::vec::Vec<iroha_sumeragi::api::Event>>":
            st.fields["events"] = "[]"
            return cont(st, Sym("val", cur, "Events"))
        if self.stage_mode and name == "commits" and op == "front" and not args[0].b:
            lines = []
            child = st.copy()
            child.known[f"front_{bb}"] = ("none", [])
            lines.append(f"| [] => {cont(child, Sym('val', f'front_{bb}', 'OptCommit'))}")
            child = st.copy()
            c = child.name("c")
            child.known[f"front_{bb}"] = ("some", [c])
            lines.append(f"| {c} :: _ => {cont(child, Sym('val', f'front_{bb}', 'OptCommit'))}")
            return f"(match {cur} with\n" + "\n".join(lines) + ")"
        if self.stage_mode and name == "events" and op == "push" and f == "std::vec::Vec::<iroha_sumeragi::api::Event>::push":
            v = args[1]
            if not (v.tag == "val" and v.b == "Event"):
                arg = re.fullmatch(r"(?:move|copy) _(\d+)", t.args[1].strip())
                defs: dict[int, list[str]] = {}
                for b in self.fn.blocks.values():
                    for row in b.rows:
                        if dm := re.fullmatch(r"_(\d+) = (.+);", row):
                            defs.setdefault(int(dm[1]), []).append(dm[2])
                if self.an.push_kind(self.fn, defs, int(arg[1]) if arg else None, bb) != "push":
                    raise Unsupported(f"bb{bb}: untracked BlockApplied push")
                st.fields["events"] = f"({cur} ++ (o.quiet {bb}).map Quiet.event)"
                self.sites.append((bb, "events"))
                return cont(st, OPAQUE)
        if name == "halted" and op == "is_some" and not args[0].b:
            return cont(st, Sym("val", f"{cur}.isSome", "Bool"))
        raise Unsupported(f"bb{bb}: {f} on {name}")

    def eager(self, st: State, expr: str, kind: Kind, kname: str, cont) -> str:
        lines = []
        for ctor in kind.ctors:
            child = st.copy()
            names = [child.name() for _ in ctor.fields]
            child.known[expr] = (ctor.lean, names)
            lines.append(f"| .{ctor.lean}{''.join(' ' + n for n in names)} => {cont(child, Sym('val', expr, kname))}")
        return f"(match {expr} with\n" + "\n".join(lines) + ")"

    def local_call(self, bb, st: State, t: Term, args, cont) -> str:
        if t.func == "std::collections::VecDeque::<iroha_sumeragi::api::Event>::push_back":
            v = args[1]
            if v.tag != "val" or v.b != "Event":
                raise Unsupported(f"bb{bb}: push_back of an untracked event")
            st.fields["local"] = f"({st.fields['local']} ++ [{v.a}])"
            return cont(st, OPAQUE)
        raise Unsupported(f"bb{bb}: {t.func} on local")

    def exec_call(self, bb, st: State, t: Term, args, cont) -> str:
        if t.func == "ExecSched::take_events":
            exe = st.fields["exec"]
            st.fields["exec"] = f"(takeEvents {exe}).1"
            return cont(st, Sym("val", f"(takeEvents {exe}).2", "Events"))
        raise Unsupported(f"bb{bb}: {t.func} on exec")

    def route(self, bb: int, st: State) -> Sym:
        callee = self.an.resolve("driver::Kernel::route", self.fn.params[0][1])
        effects = self.an.writes(callee)
        allowed = {
            Effect("kernel", self.kf["local"], "push_back"),
            Effect("kexec", self.ef["commits"], "push_back"),
            Effect("kexec", self.ef["events"], "push"),
            Effect("kexec", self.ef["events"], "take"),
        }
        bad = {
            e
            for e in effects
            if e not in allowed
            and (
                (e.owner == "kexec" and e.field in self.modeled and self.modeled[e.field] in ("commits", "applied", "events"))
                or (e.owner == "kernel" and e.field in (self.kf["local"], self.kf["exec"]))
                or e.op == "ba"
            )
        }
        if bad:
            raise Unsupported(f"route effects outside its frame: {sorted(map(str, bad))}")
        touched = {self.modeled[e.field] for e in effects if e.owner == "kexec" and e.field in self.modeled}
        self.route_touched = touched
        exe, loc, r = st.fields["exec"], st.fields["local"], f"(o.route {bb} items)"
        updates = []
        if "running" in touched:
            updates.append(f"running := {r}.running")
        if "commits" in touched:
            updates.append(f"commits := {exe}.commits ++ {r}.enqueued")
        if "halted" in touched:
            updates.append(f"halted := {r}.halted")
        updates.append(f"events := {r}.events.map Quiet.event")
        st.fields["exec"] = "{ " + exe + " with " + ", ".join(updates) + " }"
        if Effect("kernel", self.kf["local"], "push_back") in effects:
            st.fields["local"] = f"({loc} ++ {r}.answers.map Quiet.event)"
        self.sites.append((bb, "route"))
        return OPAQUE


# ================================================================ programs


def record(fields: dict[str, str]) -> str:
    return "{ " + ", ".join(f"{n} := {fields[n]}" for n in MODELED) + " }"


def exec_state() -> dict[str, str]:
    return {n: f"s.{n}" for n in MODELED}


def finish_done(w: Walker, st: State) -> str:
    ret = st.env.get(0, OPAQUE)
    if ret.tag == "val":
        r = ret.a
    elif st.ret is not None:
        r = st.ret
    else:
        raise Unsupported("done returns an untracked value")
    return f"some ({record(st.fields)}, {r})"


def finish_unit(w: Walker, st: State) -> str:
    return f"some {record(st.fields)}"


def finish_take(w: Walker, st: State) -> str:
    ret = st.env.get(0, OPAQUE)
    if ret.tag != "val" or ret.b != "Events":
        raise Unsupported("take_events returns an untracked value")
    return f"({record(st.fields)}, {ret.a})"


def finish_new(w: Walker, st: State) -> str:
    ret = st.env.get(0, OPAQUE)
    if ret.tag != "val" or ret.b != "Sched":
        raise Unsupported("new returns an untracked value")
    return record(ret.a)


def finish_pure(w: Walker, st: State) -> str:
    ret = st.env.get(0, OPAQUE)
    if ret.tag != "val":
        raise Unsupported("pure function returns an untracked value")
    return ret.a


def finish_kernel(w: Walker, st: State) -> str:
    return f"some {{ exec := {st.fields['exec']}, localQueue := {st.fields['local']} }}"


def run(an: Analysis, fn: Fn, kinds, profile: str, finish, env: dict[int, Sym], fields: dict[str, str],
        walk_all: bool = False) -> tuple[str, Walker]:
    w = Walker(an, fn, kinds, profile, finish)
    w.walk_all = walk_all
    st = State(dict(env), dict(fields), {}, frozenset(), [0])
    return w.walk(0, st), w


def indent(term: str, pad: str = "  ") -> str:
    """Indent a generated term; unused pattern variables become `_`."""
    names = re.findall(r"(?:\| [.\w]+(?: \w+)*|\| \w+ :: \w+) =>", term)
    bound = {v for alt in names for v in re.findall(r"\b([a-z]+\d+)\b", alt)}
    for v in bound:
        if len(re.findall(rf"\b{v}\b", term)) == 1:
            term = re.sub(rf"\b{v}\b", "_", term)
    return "\n".join(pad + line for line in term.split("\n"))


# ================================================================ global checks


def guard_edges(fn: Fn, scrut_type: str, value: int) -> set[tuple[int, int]]:
    """Edges leaving a switch on the discriminant of a place of `scrut_type` with `value`."""
    edges = set()
    for n, b in fn.blocks.items():
        if b.cleanup:
            continue
        t = parse_term(b.term)
        if t.kind != "switch" or not (m := re.fullmatch(r"move _(\d+)", t.op)):
            continue
        local = int(m[1])
        defs = [r for r in b.rows if r.startswith(f"_{local} = discriminant(")]
        if len(defs) != 1:
            continue
        place = parse_place(defs[0][len(f"_{local} = discriminant(") : -2])
        ty = place[3] if place[0] == "field" else fn.locals.get(place[1]) if place[0] == "local" else None
        if ty == scrut_type:
            for v, tg in zip(t.values, t.targets):
                if v == value:
                    edges.add((n, tg))
    return edges


def global_checks(fns: list[Fn], an: Analysis, tags, done: Fn) -> list[str]:
    facts = []
    # 1. one BlockApplied construction, in done, cut off by every guard
    if len(an.ba_sites) != 1 or an.ba_sites[0][0] is not done:
        raise Unsupported(f"BlockApplied is constructed at {[(f.short(), n) for f, n in an.ba_sites]}")
    site = an.ba_sites[0][1]
    cfg = normal_cfg(done)
    guards = {
        "running Commit": guard_edges(done, RUNNING, tags["Running"]["Commit"]),
        "completion Committed": guard_edges(done, DONE, tags["ExecDone"]["Committed"]),
        "result Ok": guard_edges(done, f"std::result::Result<std::boxed::Box<iroha_sumeragi::types::AppliedConfig>, {PUBERR}>", 0),
        "popped front": guard_edges(
            done,
            "std::ops::ControlFlow<std::option::Option<std::convert::Infallible>, std::sync::Arc<sumeragi::driver::exec::Commit>>",
            0,
        ),
    }
    if site not in reach(cfg, 0):
        raise Unsupported("BlockApplied site unreachable")
    for name, edges in guards.items():
        if not edges or site in reach(cfg, 0, cut=edges):
            raise Unsupported(f"BlockApplied site bb{site} is not guarded by {name}")
    facts.append(f"BlockApplied: one construction, done bb{site}, guarded by {', '.join(guards)}")
    # 2. writers of commits, applied, events and local over the whole slice
    ef, kf = an.ef, an.kf
    commits, applied, events, local = set(), set(), set(), set()
    for f in fns:
        owner = an.owner(f)
        if owner is None:
            continue
        effects, _ = an.direct(f, [n for n, b in f.blocks.items() if not b.cleanup])
        for e in effects:
            key = (f.short(), e.op)
            if e.owner == "exec" and e.field == ef["commits"]:
                commits.add(key)
            if e.owner == "exec" and e.field == ef["applied"]:
                applied.add(key)
            if e.owner == "exec" and e.field == ef["events"]:
                events.add(key)
            if e.owner == "kexec" and e.field in (ef["commits"], ef["applied"], ef["events"]):
                raise Unsupported(f"{f.short()} writes exec field {e.field} through Kernel")
            if e.owner == "kernel" and e.field == kf["local"]:
                local.add(key)
    if commits != {("commit", "push_back"), ("done", "pop_front")}:
        raise Unsupported(f"commits writers {sorted(commits)}")
    if {k for k, _ in applied} - {"done"}:
        raise Unsupported(f"applied writers {sorted(applied)}")
    if {op for _, op in events} - {"push", "ba", "take"} or {k for k, op in events if op == "take"} != {"take_events"}:
        raise Unsupported(f"events writers {sorted(events)}")
    if {k for k, op in events if op == "ba"} != {"done"}:
        raise Unsupported("BlockApplied push outside done")
    expected_local = {("next_input", "pop_front"), ("deliver", "push_back"), ("complete", "extend"), ("collect", "push_back")}
    if local != expected_local:
        raise Unsupported(f"local writers {sorted(local)}")
    facts.append("commits: commit push_back, done pop_front")
    facts.append("applied: written only by done")
    pushers = sorted({k for k, op in events if op == "push"})
    facts.append(f"events: fresh non-BlockApplied pushes in {', '.join(pushers)}; taken only by take_events")
    facts.append("local: " + ", ".join(f"{k} {op}" for k, op in sorted(local)))
    # 3. route reaches neither done nor a local pop
    route = find(fns, "route", f"&mut {KERNEL}", "mod.rs")
    reff = an.writes(route)
    if any(e.op == "ba" for e in reff) or Effect("kexec", ef["commits"], "pop_front") in reff:
        raise Unsupported("Kernel::route can reach ExecSched::done")
    if any(e.owner == "kernel" and e.field == kf["local"] and e.op != "push_back" for e in reff):
        raise Unsupported("Kernel::route consumes local")
    if any(e.owner == "kexec" and e.field == ef["applied"] for e in reff):
        raise Unsupported("Kernel::route writes applied")
    facts.append("route: no BlockApplied, no pop of commits or local, no write of applied")
    return facts


# ================================================================ Lean text


def header_text(tags, layouts, facts, sites, generator: str) -> str:
    return ""


def lean_types(tags) -> str:
    running = " | ".join(camel(n) for n in sorted(tags["Running"], key=tags["Running"].get))
    perr = []
    for n in sorted(tags["PublicationError"], key=tags["PublicationError"].get):
        perr.append(f"  | {camel(n)}" + (" (owner : Nat)" if n == "RecoveryRefusal" else ""))
    done = []
    for n in sorted(tags["ExecDone"], key=tags["ExecDone"].get):
        args = []
        for _, ty in DONE_FIELDS[n]:
            if ty == "bool":
                args.append("(durable : Bool)")
            else:
                args.append(f"(r : Except PubError ({OK_PAYLOAD.get(n, ('Unit', ''))[0]}))")
        done.append(f"  | {camel(n)}" + "".join(" " + a for a in args))
    return f"""/-- `exec::Running`; payloads are not modelled. -/
inductive Running where
  | {running}
  deriving DecidableEq, Repr

/-- `PublicationError`; only the refusal owner is modelled. -/
inductive PubError where
{chr(10).join(perr)}
  deriving DecidableEq, Repr

/-- `ExecDone`: each `Result<_, PublicationError>` payload, the durable flag of
`Appended`, the configuration of `Committed(Ok _)` and the local result of
`Prepared(Ok _)`. Other payloads are not modelled. -/
inductive Done where
{chr(10).join(done)}

/-- The result of `ExecDone::into_recovery_refusal`: `Ok(owner)` or `Err(done)`. -/
inductive Classified where
  | refused (owner : Nat)
  | normal (d : Done)

/-- `BlockHeader`: its identity and its `height` field. -/
structure Header where
  id : Nat
  height : UInt64
  deriving DecidableEq, Repr

/-- `AvailableBody`: its identity and the stored header returned by `header()`. -/
structure Body where
  id : Nat
  header : Header
  deriving DecidableEq, Repr

/-- `Qc`: `block_hash` and the remaining fields as one identity. -/
structure Qc where
  blockHash : Nat
  rest : Nat
  deriving DecidableEq, Repr

/-- `exec::Commit {{ block, qc }}`. -/
structure Commit where
  block : Body
  qc : Qc
  deriving DecidableEq, Repr

/-- `iroha_sumeragi::api::Event`: `BlockApplied`, `PublicationRecoveryRequired`
and every other variant by its tag and an identity. -/
inductive Event where
  | blockApplied (height : UInt64) (blockHash : Nat) (header : Header) (config : Nat)
  | recovery (height : UInt64)
  | other (tag id : Nat)
  deriving DecidableEq, Repr

/-- An event pushed by a summarised region: never `BlockApplied`. -/
inductive Quiet where
  | recovery (height : UInt64)
  | other (tag id : Nat)
  deriving DecidableEq, Repr

def Quiet.event : Quiet → Event
  | .recovery h => .recovery h
  | .other t i => .other t i

/-- The modelled part of `ExecSched`. -/
structure Sched where
  running : Option Running
  commits : List Commit
  applied : UInt64
  halted : Option Nat
  events : List Event

/-- Values of summarised regions, by the MIR block that starts them. -/
structure Oracle where
  quiet : Nat → List Quiet
  running : Nat → Option Running
  halted : Nat → Option Nat
  ret : Nat → Option UInt64
"""


def generate_all(mir: str) -> tuple[str, str]:
    fns = functions(mir)
    tags = {
        "Running": debug_tags(fns, "exec::Running"),
        "ExecDone": debug_tags(fns, "ExecDone"),
        "PublicationError": debug_tags(fns, "driver::traits::PublicationError", publication_debug_span()),
        "Event": event_tags(),
    }
    exec_layout = aggregate_layout(fns, "ExecSched")
    kernel_layout = aggregate_layout(fns, "driver::Kernel")
    commit_layout = aggregate_layout(fns, "exec::Commit")
    for name in MODELED:
        if name not in exec_layout:
            raise Unsupported(f"ExecSched has no field {name}")
    if commit_layout != ["block", "qc"] or "local" not in kernel_layout or "exec" not in kernel_layout:
        raise Unsupported("Commit or Kernel layout")
    qc = source_fields("crates/iroha_sumeragi/src/message.rs", "pub struct Qc {")
    header = source_fields("crates/iroha_sumeragi/src/message.rs", "pub struct BlockHeader {")
    STRUCTS.clear()
    STRUCTS["Commit"] = {
        0: ("block", "Body", "iroha_sumeragi::availability::AvailableBody"),
        1: ("qc", "Qc", "iroha_sumeragi::message::Qc"),
    }
    STRUCTS["Qc"] = {qc.index("block_hash"): ("blockHash", "Hash", "iroha_sumeragi::types::Hash32")}
    STRUCTS["Header"] = {header.index("height"): ("height", "U64", "u64")}
    kinds = build_kinds(tags)
    an = Analysis(fns, exec_layout, kernel_layout)
    done = find(fns, "done", f"&mut {EXEC}", "exec.rs")
    if [t for _, t in done.params] != [f"&mut {EXEC}", "u64", "ExecDone"] or done.ret != "std::option::Option<u64>":
        raise Unsupported("done signature")
    facts = global_checks(fns, an, tags, done)
    selfsym = {1: Sym("self")}
    done_term, wd = run(an, done, kinds, "exec", finish_done, {**selfsym, 2: Sym("val", "now", "U64"), 3: Sym("val", "d", "Done")}, exec_state())
    irr = [f for f in fns if f.name.endswith(">::into_recovery_refusal") and f.params == [(1, "ExecDone")]]
    if len(irr) != 1:
        raise Unsupported("into_recovery_refusal")
    irr_term, _ = run(an, irr[0], kinds, "pure", finish_pure, {1: Sym("val", "d", "Done")}, {})
    commit = find(fns, "commit", f"&mut {EXEC}", "exec.rs")
    commit_term, _ = run(
        an,
        commit,
        kinds,
        "exec",
        finish_unit,
        {**selfsym, 2: Sym("val", "block", "Body"), 3: Sym("val", "qc", "Qc")},
        exec_state(),
    )
    take = find(fns, "take_events", f"&mut {EXEC}", "exec.rs")
    take_term, _ = run(an, take, kinds, "exec", finish_take, selfsym, exec_state())
    new = scheduler_constructor(fns, done)
    new_term, _ = run(an, new, kinds, "pure", finish_new, {1: Sym("val", "applied", "U64")}, {})
    if "none" in take_term.split() or "none" in new_term.split():
        raise Unsupported("take_events or new without a normal return")

    sites = sorted(set(wd.sites))
    now = "now" if re.search(r"\bnow\b", done_term) else "_now"
    head = program_header(fns, facts, sites, [done, irr[0], commit, take, new])
    program = f"""{head}
namespace Sumeragi.CompiledExecQueueProgram

{lean_types(tags)}
/-- `ExecDone::into_recovery_refusal`. -/
def intoRecoveryRefusal (d : Done) : Classified :=
{indent(irr_term)}

/-- `ExecSched::done(now, done)` on a normal return. -/
def done (o : Oracle) (s : Sched) ({now} : UInt64) (d : Done) : Option (Sched × Option UInt64) :=
{indent(done_term)}

/-- `ExecSched::commit(block, qc)`. -/
def commit (s : Sched) (block : Body) (qc : Qc) : Option Sched :=
{indent(commit_term)}

/-- `ExecSched::take_events`. -/
def takeEvents (s : Sched) : Sched × List Event :=
{indent(take_term)}

/-- `ExecSched::new(applied, ..)`. -/
def new (applied : UInt64) : Sched :=
{indent(new_term)}

end Sumeragi.CompiledExecQueueProgram
"""
    collect = find(fns, "collect", f"&mut {KERNEL}", "mod.rs")
    collect_text = generate_collect(an, collect, kinds)
    LAST_FNS[:] = [fns, tags, exec_layout, kernel_layout, qc]
    return program, collect_text


LAST_FNS: list = []


def generate_outputs(mir: str) -> dict[Path, str]:
    """Every generated program, keyed by its output path."""
    program, collect = generate_all(mir)
    fns, tags, exec_layout, kernel_layout, qc = LAST_FNS
    return {OUTPUT: program, COLLECT_OUTPUT: collect, STAGE_OUTPUT: generate_stage(fns, tags, exec_layout, kernel_layout, qc)}


def finish_step(w: Walker, st: State) -> str:
    ret = st.env.get(0, OPAQUE)
    if ret.tag != "val":
        raise Unsupported("commit_step returns an untracked value")
    return f"some ({record(st.fields)}, {ret.a})"


def stage_checks(fns: list[Fn], an: Analysis) -> list[str]:
    """Writers of the stage cursor and issuers of the commit stages over the whole slice."""
    facts = []
    writers: set[tuple[str, str]] = set()
    for f in fns:
        if an.owner(f) != "exec":
            continue
        effects, _ = an.direct(f, [n for n, b in f.blocks.items() if not b.cleanup])
        for e in effects:
            if e.owner == "exec" and e.field in (an.ef["stage"], an.ef["appended"]):
                writers.add((f.short(), e.op))
    if {k for k, _ in writers} != {"done"}:
        raise Unsupported(f"stage writers {sorted(writers)}")
    facts.append("stage, appended: written only by done")
    issuers = set()
    for f in fns:
        for b in f.blocks.values():
            if b.cleanup:
                continue
            for row in b.rows:
                if re.search(r"= (?:sumeragi::driver::)?exec::Running::(?:" + "|".join(STAGE_OPS) + r");", row):
                    issuers.add(f.short())
    if issuers != {"commit_step"}:
        raise Unsupported(f"Running::Prepare/Append/Commit constructed in {sorted(issuers)}")
    facts.append("Running::Prepare, Append, Commit: constructed only in commit_step")
    callers = set()
    for f in fns:
        for b in f.blocks.values():
            t = parse_term(b.term)
            if t.kind == "call" and t.func == "ExecSched::commit_step":
                callers.add(f.short())
    if callers != {"next"}:
        raise Unsupported(f"commit_step called from {sorted(callers)}")
    facts.append("commit_step: called only from next")
    facts.append(next_guard(fns, an))
    facts.append(running_moves(fns))
    facts.append(deliver_callers(fns))
    return facts


def deliver_callers(fns: list[Fn]) -> str:
    """`Kernel::deliver` is a listed entry point with no production caller."""
    hits = set()
    pattern = re.compile(r"\b(?:driver::)?Kernel::deliver\b(?!_)")
    for f in fns:
        if "sumeragi/driver/tests" in f.name:
            continue
        for b in f.blocks.values():
            t = parse_term(b.term)
            if (t.kind == "call" and pattern.fullmatch(t.func)) or any(pattern.search(r) for r in b.rows):
                hits.add(f.short())
    if hits:
        raise Unsupported(f"Kernel::deliver called from {sorted(hits)}")
    return "Kernel::deliver: no caller outside driver/tests"


def is_some_guard(fn: Fn, field: int, ty: str) -> tuple[int, int]:
    """The false edge of `if self.<field>.is_some()` (a switch on the call result)."""
    hits = []
    for n, b in fn.blocks.items():
        t = parse_term(b.term)
        if b.cleanup or t.kind != "call" or t.func != f"std::option::Option::<{ty}>::is_some":
            continue
        ref = re.fullmatch(r"move _(\d+)", t.args[0]) if t.args else None
        if not ref or f"_{ref[1]} = &((*_1).{field}: " not in "\n".join(b.rows):
            continue
        sw = parse_term(fn.blocks[t.targets[0]].term)
        if sw.kind != "switch" or sw.op != f"move {t.dest}" or 0 not in sw.values:
            raise Unsupported(f"{fn.short()} bb{n}: is_some of field {field} is not switched on")
        hits.append((t.targets[0], sw.targets[sw.values.index(0)]))
    if len(hits) != 1:
        raise Unsupported(f"{fn.short()}: {len(hits)} is_some guards of field {field}")
    return hits[0]


def next_guard(fns: list[Fn], an: Analysis) -> str:
    """Every call of commit_step in next passes `halted.is_some()` and `running.is_some()` false,
    and nothing on the way writes `running` or `halted`."""
    nxt = find(fns, "next", f"&mut {EXEC}", "exec.rs")
    cfg = normal_cfg(nxt)
    halted = is_some_guard(nxt, an.ef["halted"], "HaltReason")
    running = is_some_guard(nxt, an.ef["running"], "exec::Running")
    calls = {n for n, b in nxt.blocks.items()
             if not b.cleanup and parse_term(b.term).kind == "call" and parse_term(b.term).func == "ExecSched::commit_step"}
    if not calls:
        raise Unsupported("next does not call commit_step")
    for edge in (halted, running):
        if calls & reach(cfg, 0, cut={(edge[0], s) for s in cfg[edge[0]] if s != edge[1]}) != calls:
            raise Unsupported("a commit_step call in next is not behind its guard")
        if calls & reach(cfg, 0, cut={edge}):
            raise Unsupported(f"a commit_step call in next bypasses the guard at bb{edge[0]}")
    back = {n for n in cfg if reach(cfg, n) & calls}
    between = ((reach(cfg, halted[1]) | reach(cfg, running[1])) & back) - calls
    touched = {e for e in an.region(nxt, between)
               if e.owner == "exec" and e.field in (an.ef["running"], an.ef["halted"])}
    if touched or 0 in between:
        raise Unsupported(f"next writes running or halted before commit_step: {sorted(map(str, touched))}")
    return "commit_step: next calls it only after halted.is_some() and running.is_some() are false, writing neither before"


RUNNING_TY = "std::option::Option<sumeragi::driver::exec::Running>"


def running_moves(fns: list[Fn]) -> str:
    """Only done takes, replaces or moves the `running` slot (so a stage `Running` value
    cannot leave it and come back elsewhere)."""
    movers = set()
    calls = re.compile(r"(?:std::option::Option::<(?:sumeragi::driver::)?exec::Running>::(?:take|replace|insert|get_or_insert\w*|clone)"
                       r"|std::mem::(?:take|replace|swap)::<std::option::Option<(?:sumeragi::driver::)?exec::Running>>"
                       r"|<std::option::Option<(?:sumeragi::driver::)?exec::Running> as std::clone::Clone>::clone)$")
    for f in fns:
        for b in f.blocks.values():
            if b.cleanup:
                continue
            t = parse_term(b.term)
            if t.kind == "call" and calls.match(t.func):
                movers.add(f.short())
            for row in b.rows:
                rhs = row.split(" = ", 1)[1] if " = " in row else ""
                if re.search(r"(?:move|copy) \(\*?_\d+[^;]*: " + re.escape(RUNNING_TY) + r"\)", rhs) and RUNNING_TY in rhs:
                    movers.add(f.short())
    if movers != {"done"}:
        raise Unsupported(f"running moved out in {sorted(movers)}")
    return "running: taken or moved out only by done"


def generate_stage(fns: list[Fn], tags, exec_layout, kernel_layout, qc_fields) -> str:
    """The commit-stage program: done, commit_step, commit, take_events and new with the stage cursor."""
    global MODELED
    saved, saved_qc = MODELED, dict(STRUCTS["Qc"])
    MODELED = STAGE_MODELED
    try:
        for name in STAGE_MODELED:
            if name not in exec_layout:
                raise Unsupported(f"ExecSched has no field {name}")
        stage_tags = debug_tags(fns, "exec::Stage")
        if list(stage_tags) != ["Fresh", "Prepared", "Appended"]:
            raise Unsupported(f"Stage variants {list(stage_tags)}")
        STRUCTS["Qc"][qc_fields.index("result")] = ("@res", "Hash", "iroha_sumeragi::types::Hash32")
        kinds = build_kinds(tags)
        kinds["Stage"] = Kind("Stage", [Ctor(n, t, camel(n), []) for n, t in stage_tags.items()])
        kinds["OptHash"] = Kind("Option Nat", [Ctor("None", 0, "none", []), Ctor("Some", 1, "some", [(0, "Hash")])])
        an = Analysis(fns, exec_layout, kernel_layout)
        facts = stage_checks(fns, an)
        selfsym = {1: Sym("self")}
        done = find(fns, "done", f"&mut {EXEC}", "exec.rs")
        done_term, wd = run(an, done, kinds, "exec", finish_done,
                            {**selfsym, 2: Sym("val", "now", "U64"), 3: Sym("val", "d", "Done")}, exec_state())
        step = find(fns, "commit_step", f"&mut {EXEC}", "exec.rs")
        if step.ret != "std::option::Option<ExecOp>":
            raise Unsupported("commit_step signature")
        step_term, ws = run(an, step, kinds, "exec", finish_step, selfsym, exec_state(), walk_all=True)
        commit = find(fns, "commit", f"&mut {EXEC}", "exec.rs")
        commit_term, _ = run(an, commit, kinds, "exec", finish_unit,
                             {**selfsym, 2: Sym("val", "block", "Body"), 3: Sym("val", "qc", "Qc")}, exec_state())
        take = find(fns, "take_events", f"&mut {EXEC}", "exec.rs")
        take_term, _ = run(an, take, kinds, "exec", finish_take, selfsym, exec_state())
        new = scheduler_constructor(fns, done)
        new_term, _ = run(an, new, kinds, "pure", finish_new, {1: Sym("val", "applied", "U64")}, {})
        if ws.sites:
            raise Unsupported(f"commit_step summarises modelled state at {ws.sites}")
        sites = sorted(set(wd.sites))
        now = "now" if re.search(r"\bnow\b", done_term) else "_now"
        listing = "\n".join(f"* bb{n}: {what}" for n, what in sites)
        compiled = "\n".join(f"* `{f.name}`" for f in (done, step, commit, take, new))
        checks = "\n".join(f"* {x}" for x in facts)
        fields = "\n".join(f"  {n} : {t}" for n, t in (
            ("running", "Option Running"), ("commits", "List Commit"), ("applied", "UInt64"),
            ("halted", "Option Nat"), ("events", "List Event"), ("stage", "Stage"), ("appended", "Bool")))
        return f"""import Sumeragi.CompiledExecQueueProgram

/-! Generated by `scripts/formal/sumeragi_exec_queue_mir.py` from dev-profile MIR
(rustc 1.99.1, `-Copt-level=0 -Cdebug-assertions=yes -Coverflow-checks=yes`).
Do not edit. Normal-return semantics: `none` marks a path without a normal return.

The queue program with the stage cursor of the front job (`stage`,
`appended`) also modelled. `res q` is the certificate's `result` field, an
opaque function of the `Qc` identity.

Compiled bodies:
{compiled}

Checked over the driver slice:
{checks}

Summarised regions of `done` (block: modelled fields they may change):
{listing}
-/
namespace Sumeragi.CompiledCommitStageProgram

open Sumeragi.CompiledExecQueueProgram

/-- `exec::Stage`. -/
inductive Stage where
  | fresh | prepared | appended
  deriving DecidableEq, Repr

/-- The three commit-stage variants of `ExecOp`, with the job they name. -/
inductive Op where
  | prepare (c : Commit)
  | append (c : Commit)
  | commit (c : Commit)
  deriving DecidableEq, Repr

/-- The modelled part of `ExecSched` with the stage cursor. -/
structure Sched where
{fields}

/-- `ExecSched::done(now, done)` on a normal return. -/
def done (res : Qc → Nat) (o : Oracle) (s : Sched) ({now} : UInt64) (d : Done) : Option (Sched × Option UInt64) :=
{indent(done_term)}

/-- `ExecSched::commit_step`. -/
def commitStep (s : Sched) : Option (Sched × Option Op) :=
{indent(step_term)}

/-- `ExecSched::commit(block, qc)`. -/
def commit (s : Sched) (block : Body) (qc : Qc) : Option Sched :=
{indent(commit_term)}

/-- `ExecSched::take_events`. -/
def takeEvents (s : Sched) : Sched × List Event :=
{indent(take_term)}

/-- `ExecSched::new(applied, ..)`. -/
def new (applied : UInt64) : Sched :=
{indent(new_term)}

end Sumeragi.CompiledCommitStageProgram
"""
    finally:
        MODELED = saved
        STRUCTS["Qc"].clear()
        STRUCTS["Qc"].update(saved_qc)


def generate_collect(an: Analysis, fn: Fn, kinds) -> str:
    cfg = normal_cfg(fn)
    headers = [n for n in cfg if any(n in cfg[m] and m > n for m in cfg)]
    loops = [n for n in headers if any(n in cfg[m] for m in reach(cfg, n) if m >= n)]
    header = min(loops) if loops else None
    t = parse_term(fn.blocks[header].term) if header is not None else None
    if t is None or t.kind != "call" or t.func != "<std::vec::IntoIter<iroha_sumeragi::api::Event> as Iterator>::next":
        raise Unsupported("collect is not a loop over the drained events")
    holder = {}

    rows = fn.blocks[header].rows
    borrow = re.fullmatch(r"_(\d+) = &mut _(\d+);", rows[0]) if rows else None
    if not borrow or t.args != [f"copy _{borrow[1]}"]:
        raise Unsupported("collect header shape")
    iterator = int(borrow[2])

    def loop_call(st: State) -> str:
        it = st.env.get(iterator, OPAQUE)
        if it.tag != "iter":
            raise Unsupported("collect loop iterator")
        return f"collectLoop o {it.a} {{ exec := {st.fields['exec']}, localQueue := {st.fields['local']} }}"

    outer = Walker(an, fn, kinds, "kernel", finish_kernel)
    outer.loop_header, outer.loop_call = header, loop_call
    st = State({1: Sym("self")}, {"exec": "k.exec", "local": "k.localQueue"}, {}, frozenset(), [0])
    entry = outer.walk(0, st)
    body = Walker(an, fn, kinds, "kernel", finish_kernel)
    body.loop_header, body.loop_call, body.in_body = header, loop_call, True
    st = State({1: Sym("self"), iterator: Sym("iter", "items")}, {"exec": "k.exec", "local": "k.localQueue"}, {}, frozenset(), [0])
    loop = body.walk(header, st)
    touched = getattr(body, "route_touched", set())
    fields = ["answers : List Quiet", "events : List Quiet"]
    if "commits" in touched:
        fields.append("enqueued : List Commit")
    if "running" in touched:
        fields.append("running : Option Running")
    if "halted" in touched:
        fields.append("halted : Option Nat")
    holder["fields"] = fields
    head = collect_header(fn, sorted(set(body.sites) | set(outer.sites)), touched)
    return f"""import Sumeragi.CompiledExecQueueProgram

{head}
namespace Sumeragi.CompiledCollectProgram

open Sumeragi.CompiledExecQueueProgram

/-- The modelled part of `driver::Kernel`. -/
structure Kernel where
  exec : Sched
  localQueue : List Event

/-- The effect of one nested `Kernel::route` call, by its block and the
events not yet drained: quiet local answers, the quiet event vector it leaves,
and its other modelled writes. -/
structure RouteEffect where
{chr(10).join('  ' + f for f in fields)}

structure Oracle where
  route : Nat → List Event → RouteEffect

/-- The loop of `Kernel::collect` over the drained events. -/
def collectLoop (o : Oracle) : List Event → Kernel → Option Kernel
  | items, k =>
{indent(loop, '    ')}

/-- `Kernel::collect`. -/
def collect (o : Oracle) (k : Kernel) : Option Kernel :=
{indent(entry)}

end Sumeragi.CompiledCollectProgram
"""


def event_tags() -> dict[str, int]:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from sumeragi_commit_route_ir import enum_tags

    return enum_tags("crates/iroha_sumeragi/src/api.rs", "Event")


def program_header(fns, facts, sites, compiled) -> str:
    lines = [
        "/-! Generated by `scripts/formal/sumeragi_exec_queue_mir.py` from dev-profile MIR",
        "(rustc 1.99.1, `-Copt-level=0 -Cdebug-assertions=yes -Coverflow-checks=yes`).",
        "Do not edit. Normal-return semantics: `none` marks a path without a normal return.",
        "",
        "Compiled bodies:",
    ]
    lines += [f"* `{f.name}`" for f in compiled]
    lines += ["", "Checked over the driver slice:"]
    lines += [f"* {fact}" for fact in facts]
    lines += ["", "Summarised regions of `done` (block: modelled fields they may change):"]
    lines += [f"* bb{n}: {what}" for n, what in sites]
    lines += ["-/"]
    return "\n".join(lines)


def collect_header(fn, sites, touched) -> str:
    lines = [
        "/-! Generated by `scripts/formal/sumeragi_exec_queue_mir.py` from dev-profile MIR.",
        "Do not edit. Normal-return semantics.",
        "",
        f"Compiled body: `{fn.name}`. A nested `Kernel::route` (recovery branch) is",
        "summarised: it cannot reach `ExecSched::done`, so it pushes no `BlockApplied`;",
        "it adds local answers only by the `push_back` of a nested `collect` of quiet",
        "events; it changes `commits` only by `ExecSched::commit` (`push_back`); it",
        f"may change: {', '.join(sorted(touched)) or 'nothing else'}.",
        "",
        "Summarised sites: " + ", ".join(f"bb{n} ({w})" for n, w in sites),
        "-/",
    ]
    return "\n".join(lines)


# ================================================================ CLI


DRIVER_DIR = "crates/iroha_core/src/sumeragi/driver/"
CRATE_SRC = "crates/iroha_core/src/"


def slice_driver(core_mir: str) -> str:
    """The driver slice of a whole ``iroha_core`` MIR (the one slicing rule).

    rustc writes MIR bodies in HIR body-owner order, which follows the module
    tree, so the bodies of ``sumeragi::driver`` and its submodules are one
    contiguous run. The slice is every ``fn`` body from the first to the last
    body whose header names a location under ``sumeragi/driver/`` (an
    ``<impl at ...>`` owner or a ``{closure@...}`` type): the driver methods
    and closures, and the driver's free functions and trait default bodies,
    whose headers carry no location. Fails if a header inside the run names a
    location of another ``iroha_core`` source file. Each body is preceded by
    ``// iroha_core.mir line N`` (1-based line of its header).
    """
    lines = core_mir.split("\n")
    items: list[tuple[int, int]] = []
    i = 0
    while i < len(lines):
        if lines[i].startswith("fn "):
            j = i + 1
            while j < len(lines) and lines[j] != "}":
                j += 1
            if j == len(lines):
                raise Unsupported(f"unterminated MIR body at line {i + 1}")
            items.append((i, j))
            i = j + 1
        else:
            i += 1
    located = [k for k, (a, _) in enumerate(items) if DRIVER_DIR in lines[a]]
    if not located:
        raise Unsupported("no body located in sumeragi/driver/")
    run = items[located[0] : located[-1] + 1]
    out = []
    for a, b in run:
        head = lines[a]
        for m in re.finditer(re.escape(CRATE_SRC) + r"([\w/]+\.rs)", head):
            if not (CRATE_SRC + m[1]).startswith(DRIVER_DIR):
                raise Unsupported(f"driver run contains a body of {m[1]} at line {a + 1}: {head[:100]}")
        out.append(f"// iroha_core.mir line {a + 1}")
        out.extend(lines[a : b + 1])
        out.append("")
    return "\n".join(out)


def compile_driver_mir() -> str:
    """Emit dev-profile ``iroha_core`` MIR with the pinned compiler (as
    ``sumeragi_commit_route_ir.py`` does) and return its driver slice."""
    import tempfile

    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from sumeragi_reducer_mir import compile_library

    import subprocess

    import sumeragi_reducer_mir

    with tempfile.TemporaryDirectory(prefix="sumeragi-exec-queue-") as temp:
        core = Path(temp) / "iroha_core.mir"
        try:
            compile_library("iroha_core", core)
        except (sumeragi_reducer_mir.Unsupported, subprocess.CalledProcessError) as error:
            raise Unsupported(f"fresh iroha_core MIR compile failed: {error}") from error
        return slice_driver(core.read_text(encoding="utf-8"))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--mir", type=Path, help="driver MIR slice (as written by --slice)")
    source.add_argument("--mir-core", type=Path, help="whole iroha_core MIR, sliced by slice_driver")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--print", action="store_true")
    mode.add_argument("--slice", type=Path, metavar="OUT", help="write the driver slice of --mir-core to OUT")
    args = parser.parse_args(argv)
    if args.slice is not None and args.mir_core is None:
        parser.error("--slice needs --mir-core")
    if args.mir is None and args.mir_core is None and not args.check:
        parser.error("--write and --print need --mir or --mir-core")
    try:
        if args.mir is not None:
            mir = args.mir.read_text(encoding="utf-8")
        elif args.mir_core is not None:
            mir = slice_driver(args.mir_core.read_text(encoding="utf-8"))
        else:
            mir = compile_driver_mir()
        if args.slice is not None:
            args.slice.write_text(mir, encoding="utf-8")
            return 0
        outputs = generate_outputs(mir)
    except Unsupported as error:
        print(f"unsupported: {error}", file=sys.stderr)
        return 1
    if args.print:
        for path, text in outputs.items():
            print(f"=== {path.name}\n{text}")
        return 0
    if args.write:
        for path, text in outputs.items():
            path.write_text(text)
        return 0
    stale = [path.name for path, text in outputs.items() if not path.is_file() or path.read_text() != text]
    if stale:
        print("stale: " + ", ".join(stale), file=sys.stderr)
        return 1
    print(", ".join(path.name for path in outputs) + " match the MIR")
    return 0


def generate(mir: str) -> str:
    """The ExecSched program (the translator's primary OUTPUT)."""
    return generate_all(mir)[0]


if __name__ == "__main__":
    sys.exit(main())
