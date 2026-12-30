"""Translate the reducer's CommitQC intake from the pinned production MIR.

Three parts, all read from the supplied compiler output:

* The call graph from every call site of `install_commit` and `commit_height`
  back to the public entries. Every function on it must be an inherent `Core`
  method, called only by direct calls; any other textual reference to one of
  them (a function-item value, a pointer cast, a call from a closure body) is
  rejected because it could be an indirect call. The only public functions on
  the graph, and its only roots, are `Core::handle` and `Core::new`.
* The arguments at each call site: the `Via` passed to `commit_height`, the
  `PqcVia` passed to `on_qc`, and where the QC argument comes from. They are
  resolved through single dominating definitions (the two-armed `Via` choice
  in `on_qc` is compiled as a corridor).
* The normal paths of three corridors: `on_qc` from its entry, the loop body
  of `process_sync_buffer` and the recommit step of `restore` (with
  `check_recommit` inlined) up to the call. Each statement, terminator and call
  on a path that can reach the call is interpreted; anything else is
  `Unsupported`. Branches whose successor cannot reach the call are pruned and
  contribute their condition. Calls that only read state become named
  observations; the only state writes allowed are the sync buffer bookkeeping.
  Compiler-inserted pointer alignment and null checks on box dereferences take
  their success edge, as in the other reducer translators.
"""
from __future__ import annotations

import argparse
import re
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

import sumeragi_reducer_mir as mir_reader
from rust_text import mask_rust_comments
from sumeragi_dispatch_mir import CALLS as DISPATCH_CALLS, FINISH as DISPATCH_FINISH
from sumeragi_reducer_mir import Unsupported

ROOT = mir_reader.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledIntakeProgram.lean"
MACHINE = "crates/iroha_sumeragi/src/machine"
COMMIT = "round::<impl Core>::commit_height"
INSTALL = "round::<impl Core>::install_commit"
ON_QC = "votes::<impl Core>::on_qc"
ROOTS = ("Core::handle", "restart::<impl Core>::new")
VIA = {"Formed": "formed", "Qc": "qc", "ParentQc": "parentQC", "Status": "status", "Sync": "sync"}
PQC = {"Wire": "wire", "Timeout": "timeout", "Tc": "tc", "Formed": "formed"}
LEAN_RESERVED = {"at", "by", "do", "end", "fun", "have", "if", "in", "let", "match", "open",
                 "show", "then", "else", "from", "where", "with", "for", "unless", "return"}
NORMAL = r" -> \[return: (bb\d+), unwind(?:: bb\d+| continue| unreachable)\];"


def insist(ok, message):
    if not ok:
        raise Unsupported("intake MIR: " + str(message))


# ---------------------------------------------------------------- items

@dataclass(frozen=True)
class Item:
    name: str
    params: str
    start: int
    body: str
    ctfe: bool


IMPL = re.compile(r"(?P<module>[\w:]+)::<impl at (?P<path>crates/iroha_sumeragi/src/[\w/]+)\.rs:"
                  r"(?P<line>\d+):(?P<col>\d+): (?P<line2>\d+):(?P<col2>\d+)>::(?P<method>\w+)")


@lru_cache(maxsize=2)
def items(mir: str) -> tuple[Item, ...]:
    result = []
    for hit in re.finditer(r"^fn (.+?)\((.*)\) -> .+ \{$", mir, re.M):
        end = mir.find("\n}", hit.end())
        insist(end >= 0, "unterminated item " + hit[1])
        before = mir[:hit.start()].rstrip("\n").rsplit("\n", 1)[-1]
        result.append(Item(hit[1], hit[2], hit.start(), mir[hit.start():end + 2],
                           before == "// MIR FOR CTFE"))
    insist(result, "no MIR items")
    return tuple(result)


def callname(name: str) -> str | None:
    """The trimmed path rustc prints at call sites of an inherent Core method."""
    match = IMPL.fullmatch(name)
    if not match:
        return None
    if match["path"] == MACHINE + "/mod":
        return "Core::" + match["method"]
    return f"{match['module']}::<impl Core>::{match['method']}"


def resolve(mir: str, call: str) -> Item:
    found = [item for item in items(mir) if not item.ctfe and callname(item.name) == call]
    insist(len(found) == 1, f"expected one body for {call}")
    return found[0]


def enclosing(mir: str, offset: int) -> Item:
    candidates = [item for item in items(mir) if item.start <= offset < item.start + len(item.body)]
    insist(len(candidates) == 1, f"no unique item encloses offset {offset}")
    return candidates[0]


def reference_pattern(call: str) -> re.Pattern:
    """Every spelling rustc uses for the function item: trimmed or crate-qualified."""
    method = call.rsplit("::", 1)[1]
    if call.startswith("Core::"):
        owner = r"(?:Core|machine::<impl (?:machine::)?Core>)"
    else:
        module = call.split("::<impl Core>")[0].removeprefix("machine::")
        owner = r"(?:machine::)?" + re.escape(module) + r"::<impl (?:machine::)?Core>"
    # A following `::name` or `::{closure#N}` names a nested item (closure,
    # promoted constant), not the function; a turbofish `::<` is the function.
    return re.compile(r"(?<![\w:])" + owner + "::" + re.escape(method) + r"(?![\w])(?!::(?!<))")


def call_pattern(call: str) -> re.Pattern:
    return re.compile(r"        (_\d+) = " + re.escape(call) + r"\((.*)\)" + NORMAL)


def split_call(text: str) -> tuple[str, list[str]] | None:
    """`callee(args)` with balanced brackets: the callee may itself contain
    parentheses (`Result::<(), E>::is_ok`) and the arguments may be places."""
    if not text.endswith(")"):
        return None
    depth = 0
    for i in range(len(text) - 1, -1, -1):
        depth += {")": 1, "(": -1}.get(text[i], 0)
        if depth == 0:
            callee, raw = text[:i], text[i + 1:-1]
            if not callee or callee.endswith(" "):
                return None
            return callee, split_args(raw)
    return None


def split_args(raw: str) -> list[str]:
    args, depth, start = [], 0, 0
    for i, ch in enumerate(raw):
        if ch in "([{<":
            depth += 1
        elif ch in ")]}>" and not raw.startswith("->", i - 1):
            depth -= 1
        elif depth == 0 and raw.startswith(", ", i):
            args.append(raw[start:i].strip())
            start = i + 2
    insist(depth == 0, f"unbalanced arguments {raw}")
    if raw.strip():
        args.append(raw[start:].strip())
    return args


@dataclass(frozen=True)
class Call:
    caller: str
    item: Item
    line: str
    args: tuple[str, ...]


def direct_calls(mir: str, call: str) -> list[Call]:
    """All references to a function, which must all be direct calls from a Core method."""
    found = []
    for hit in reference_pattern(call).finditer(mir):
        start = mir.rfind("\n", 0, hit.start()) + 1
        end = mir.find("\n", hit.end())
        line = mir[start:end]
        site = call_pattern(call).fullmatch(line)
        insist(site, f"non-call reference to {call}: {line.strip()}")
        item = enclosing(mir, start)
        insist(not item.ctfe, f"{call} referenced in compile-time MIR")
        caller = callname(item.name)
        insist(caller is not None, f"{call} called from a closure, shim or free function {item.name}")
        found.append(Call(caller, item, line.strip(), tuple(split_args(site[2]))))
    return found


def source_checks(mir: str, call: str) -> bool:
    """The body is an inherent `impl Core` method; return whether it is bare `pub`."""
    item = resolve(mir, call)
    match = IMPL.fullmatch(item.name)
    path = ROOT / (match["path"] + ".rs")
    lines = mask_rust_comments(path.read_text(encoding="utf-8")).split("\n")
    line, col, line2, col2 = (int(match[k]) for k in ("line", "col", "line2", "col2"))
    insist(line == line2 and lines[line - 1][col - 1:col2 - 1] == "impl Core",
           f"{call} is not in an inherent impl Core")
    decl = re.compile(r"\s*(pub(?:\([\w: ]+\))?\s+)?(?:const\s+)?fn\s+" + re.escape(match["method"]) + r"\b")
    after = [m for m in (decl.match(text) for text in lines[line:]) if m]
    insist(after, f"no declaration of {call}")
    return (after[0][1] or "").strip() == "pub"


def call_graph(mir: str):
    """Reverse closure of the two installation entry points up to the public roots."""
    graph: dict[str, list[Call]] = {}
    pending = [COMMIT, INSTALL]
    while pending:
        callee = pending.pop()
        if callee in graph:
            continue
        resolve(mir, callee)
        graph[callee] = direct_calls(mir, callee)
        pending.extend(site.caller for site in graph[callee] if site.caller not in graph)
    roots = sorted(name for name, sites in graph.items() if not sites)
    insist(roots == sorted(ROOTS), f"unexpected entry points {roots}")
    public = sorted(name for name in graph if source_checks(mir, name))
    insist(public == sorted(ROOTS), f"public functions on the intake graph: {public}")
    return graph


def lean_name(call: str) -> str:
    method = call.rsplit("::", 1)[1]
    parts = method.split("_")
    name = parts[0] + "".join(p[:1].upper() + p[1:] for p in parts[1:])
    return f"«{name}»" if name in LEAN_RESERVED else name


# ---------------------------------------------------------------- layouts

def struct_fields(path: str, name: str) -> dict[str, int]:
    """Declared field order of a plain Rust struct, used when no MIR aggregate exists."""
    source = mask_rust_comments((ROOT / path).read_text(encoding="utf-8"))
    match = re.search(r"\bpub struct " + re.escape(name) + r"\s*\{(.*?)\n\}", source, re.S)
    insist(match, f"struct {name}")
    names = re.findall(r"^\s*(?:pub(?:\([\w: ]+\))?\s+)?(\w+)\s*:", match[1], re.M)
    insist(names and len(names) == len(set(names)) and "#[cfg" not in match[1], f"fields of {name}")
    return {field: i for i, field in enumerate(names)}


@lru_cache(maxsize=2)
def layouts(mir: str) -> dict[str, dict[int, str]]:
    found = {}
    for typ in ("Core", "Tip", "SyncState", "BufferedSyncEntry", "SyncEntry", "PayloadManifest",
                "BlockHeader", "Qc", "HeightConfig", "SafetyRecord", "Status", "Proposal",
                "ProposalMessage"):
        owner = "message::Proposal" if typ == "Proposal" else typ
        found[typ] = {i: n for n, i in mir_reader.fields(mir, owner).items()}
    found["EpochConfig"] = {i: n for n, i in struct_fields(
        "crates/iroha_sumeragi/src/types.rs", "EpochConfig").items()}
    return found


def short(typ: str) -> str:
    typ = typ.strip()
    while typ.startswith("&"):
        typ = typ[1:].removeprefix("mut ").strip()
    base = typ.split("<", 1)[0]
    return base.rsplit("::", 1)[-1]


def local_types(item: Item) -> dict[str, str]:
    types = {}
    for name, typ in re.findall(r"(_\d+): ([^,()]+(?:<[^>]*>)?)", item.params):
        types[name] = typ.strip()
    for name, typ in re.findall(r"^\s+let (?:mut )?(_\d+): (.+);$", item.body, re.M):
        types[name] = typ.strip()
    return types


@lru_cache(maxsize=None)
def _graph(body: str) -> dict[str, list[str]]:
    return mir_reader.blocks(body)


def graph_of(item: Item) -> dict[str, list[str]]:
    return {name: list(lines) for name, lines in _graph(item.body).items()}


def successors(end: str) -> list[str]:
    if end in ("return;", "unreachable;"):
        return []
    if end.startswith("switchInt("):
        return re.findall(r"(bb\d+)", end.split("->", 1)[1])
    jump = re.fullmatch(r"goto -> (bb\d+);", end)
    if jump:
        return [jump[1]]
    normal = re.search(r"-> \[(?:return|success): (bb\d+), unwind", end)
    if normal:
        return [normal[1]]
    if re.search(r"-> unwind (?:continue|unreachable|bb\d+);$", end):
        return []
    raise Unsupported(f"intake MIR: unrecognized terminator {end}")


@lru_cache(maxsize=None)
def item_dominators(body: str) -> dict[str, set[str]]:
    return dominators(_graph(body))


def dominators(graph: dict[str, list[str]]) -> dict[str, set[str]]:
    names = list(graph)
    preds = {n: set() for n in names}
    for n in names:
        for s in successors(graph[n][-1]):
            insist(s in graph, f"edge to missing block {s}")
            preds[s].add(n)
    dom = {n: set(names) for n in names}
    dom["bb0"] = {"bb0"}
    changed = True
    while changed:
        changed = False
        for n in names:
            if n == "bb0":
                continue
            new = set(names)
            for p in preds[n]:
                new &= dom[p]
            new = (new if preds[n] else set()) | {n}
            if new != dom[n]:
                dom[n], changed = new, True
    return dom


# ---------------------------------------------------------------- argument provenance

DEF = re.compile(r"(_\d+) = (.+);")


def definitions(graph):
    defs: dict[str, list[tuple[str, int, str]]] = {}
    for name, lines in graph.items():
        for i, line in enumerate(lines):
            match = DEF.fullmatch(line)
            if match:
                defs.setdefault(match[1], []).append((name, i, match[2]))
    return defs


def split_place(text: str) -> tuple[str, tuple]:
    """A MIR place as its root local and projections: `("deref",)`,
    `("field", index, type)` and `("variant", name)`."""
    text = text.strip()
    if re.fullmatch(r"_\d+", text):
        return text, ()
    insist(text.startswith("(") and text.endswith(")"), f"unsupported place {text}")
    inner = text[1:-1]
    if inner.startswith("*"):
        local, proj = split_place(inner[1:])
        return local, proj + (("deref",),)
    depth = 0
    for i, ch in enumerate(inner):
        if ch in "([{<":
            depth += 1
        elif ch in ")]}>":
            depth -= 1
        elif depth == 0 and ch == ".":
            field = re.fullmatch(r"\.(\d+): (.+)", inner[i:])
            insist(field, f"unsupported place {text}")
            local, proj = split_place(inner[:i])
            return local, proj + (("field", int(field[1]), field[2]),)
        elif depth == 0 and inner.startswith(" as ", i):
            variant = re.fullmatch(r" as (\w+)", inner[i:])
            insist(variant, f"unsupported place {text}")
            local, proj = split_place(inner[:i])
            return local, proj + (("variant", variant[1]),)
    raise Unsupported(f"intake MIR: unsupported place {text}")


def overlaps(left: tuple, right: tuple) -> bool:
    key = lambda proj: tuple(p[:2] for p in proj)
    a, b = key(left), key(right)
    return a[:len(b)] == b or b[:len(a)] == a


@lru_cache(maxsize=None)
def mutations(body: str) -> tuple[tuple[str, str, tuple], ...]:
    """Every place a normal block writes through a projection or borrows mutably."""
    found = []
    for line in (l for ls in _graph(body).values() for l in ls):
        lhs = line.split(" = ", 1)[0] if " = " in line else ""
        if lhs and not re.fullmatch(r"_\d+", lhs) and not lhs.startswith(("drop(", "switchInt(")):
            found.append(("written through a projection",) + split_place(lhs))
        for borrowed in re.findall(r"&(?:raw )?mut (\(.*?\)(?=[,;)\s])|_\d+\b)", line):
            try:
                root, path = split_place(borrowed)
            except Unsupported:
                root, path = re.search(r"_\d+", borrowed)[0], ()
            found.append(("mutably borrowed", root, path))
    return tuple(found)


def untouched(item: Item, local: str, proj: tuple) -> None:
    """No statement writes, or mutably borrows, a place overlapping `local` + `proj`
    other than a whole-local definition (those are the definitions followed)."""
    for what, root, path in mutations(item.body):
        insist(root != local or not overlaps(path, proj), f"{local} is {what}")


def provenance(mir: str, item: Item, local: str, block: str, seen=(), proj=()) -> tuple:
    """The value of an operand at a call, through single dominating definitions."""
    graph = graph_of(item)
    insist(local not in seen, "cyclic argument definition")
    untouched(item, local, proj)
    count = len(re.findall(r"(?:^|, )_\d+: ", item.params))
    if int(local[1:]) <= count:
        return ("param", int(local[1:]), local_types(item)[local])
    defs = definitions(graph).get(local, [])
    insist(defs, f"undefined argument {local}")
    if len(defs) > 1:
        return ("join", tuple(provenance_rhs(mir, item, rhs, b, seen + (local,)) for b, _, rhs in defs))
    where, _, rhs = defs[0]
    insist(where in item_dominators(item.body)[block], f"definition of {local} does not dominate its use")
    return provenance_rhs(mir, item, rhs, where, seen + (local,))


def place_term(mir, item, text, block, seen):
    local, proj = split_place(text)
    term = provenance(mir, item, local, block, seen, proj)
    pending = None
    for step in proj:
        if step[0] == "deref":
            insist(pending is None, "dereference of a variant")
            term = ("deref", term)
        elif step[0] == "variant":
            insist(pending is None, "nested downcast")
            pending = step[1]
        elif pending is not None:
            insist(step[1] == 0, f"field {step[1]} of variant {pending}")
            term, pending = (pending.lower(), term, short(step[2])), None
        else:
            owner = term_type(term)
            names = layouts(mir).get(owner)
            insist(names and step[1] in names, f"unknown field {step[1]} of {owner}")
            term = ("field", term, names[step[1]], short(step[2]))
    insist(pending is None, "bare downcast")
    return term


def term_type(term) -> str:
    kind = term[0]
    if kind == "param":
        return short(term[2])
    if kind == "field":
        return term[3]
    if kind in ("some", "ok") and len(term) > 2:
        return term[2]
    if kind in ("deref", "ref", "clone"):
        return term_type(term[1])
    raise Unsupported(f"intake MIR: no type for {term[0]}")


def provenance_rhs(mir, item, rhs, block, seen):
    enum = re.fullmatch(r"(Via|PqcVia)::(\w+)", rhs)
    if enum:
        return ("enum", enum[1], enum[2])
    moved = re.fullmatch(r"(?:move|copy) (.+)", rhs)
    if moved:
        return place_term(mir, item, moved[1], block, seen)
    ref = re.fullmatch(r"&(.+)", rhs)
    if ref:
        return ("ref", place_term(mir, item, ref[1], block, seen))
    tail = re.fullmatch(r"(.+)" + NORMAL.removesuffix(";"), rhs)
    call = split_call(tail[1]) if tail else None
    insist(call, f"unsupported argument definition {rhs}")
    callee, args = call

    def arg(i):
        operand = re.fullmatch(r"(?:move|copy) (_\d+)", args[i])
        insist(operand, f"argument {args[i]}")
        return provenance(mir, item, operand[1], block, seen)

    if callee in ("<Qc as Clone>::clone", "<std::option::Option<Qc> as Clone>::clone"):
        return ("clone", arg(0))
    if callee == "std::option::Option::<Qc>::as_ref":
        return ("as_ref", arg(0))
    filt = re.fullmatch(r"std::option::Option::<&?Qc>::filter::<\{closure@([^}]+)\}>", callee)
    if filt:
        insist(args[1] == "const ZeroSized: {closure@" + filt[1] + "}", "filter closure argument")
        commit_filter(mir, filt[1])
        return ("filter", arg(0))
    if callee == "form_qc":
        return ("form_qc",)
    if callee == "check_recommit":
        return ("check_recommit",)
    if callee == "BTreeMap::<u64, BufferedSyncEntry>::remove::<u64>":
        return ("remove",)
    raise Unsupported(f"intake MIR: unsupported argument call {callee}")


def commit_filter(mir: str, span: str) -> None:
    """The filter closure keeps exactly the Commit QCs (VoteKind is a fieldless enum)."""
    hits = [item for item in items(mir) if not item.ctfe and "::{closure#" in item.name
            and item.params.startswith("_1: {closure@" + span + "}, _2: ")]
    insist(len(hits) == 1, f"filter closure {span}")
    closure = hits[0]
    graph = graph_of(closure)
    insist(sorted(graph) == ["bb0", "bb1"] and graph["bb1"] == ["return;"], "filter closure shape")
    kind = {v: k for k, v in layouts(mir)["Qc"].items()}["kind"]
    lines = graph["bb0"]
    if closure.params.endswith("_2: &Qc"):
        qc = "_2"
    else:
        insist(closure.params.endswith("_2: &&Qc") and lines[0] == "_5 = no_retag copy (*_2);",
               "filter closure argument")
        qc, lines = "_5", lines[1:]
    insist(len(lines) == 3 and lines[0] == f"_3 = &((*{qc}).{kind}: message::VoteKind);",
           "filter closure reads a field other than the kind")
    promoted = re.fullmatch(r"_4 = const (.+::promoted\[\d+\]);", lines[1])
    insist(promoted, "filter closure constant")
    insist(promoted_enum(mir, closure, promoted[1]) == ("VoteKind", "Commit"), "filter keeps a non-Commit kind")
    insist(lines[2] == "_0 = <VoteKind as PartialEq>::eq(move _3, move _4) -> [return: bb1, unwind continue];",
           "filter closure comparison")
    discriminant_eq(mir, "VoteKind")


def promoted_enum(mir: str, item: Item, name: str) -> tuple[str, str]:
    """A promoted constant referenced from `item`: rustc prints its definition
    under the item's own (trimmed) name, its references under the full path."""
    index = re.fullmatch(r".+::promoted\[(\d+)\]", name)
    insist(index, f"promoted reference {name}")
    tail = item.name.rsplit(">::", 1)[-1]
    insist(name.endswith("::" + tail + f"::promoted[{index[1]}]") or name == f"{tail}::promoted[{index[1]}]",
           f"promoted {name} does not belong to {item.name}")
    hits = list(re.finditer(r"^const " + re.escape(item.name + f"::promoted[{index[1]}]") + r": &(\w+) = \{$",
                            mir, re.M))
    insist(len(hits) == 1, f"promoted constant {name}")
    end = mir.index("\n}", hits[0].end())
    body = mir[hits[0].start():end + 2]
    graph = mir_reader.blocks(body)
    const = re.fullmatch(r"_1 = (\w+)::(\w+);", graph["bb0"][0])
    insist(const and graph == {"bb0": [const[0], "_0 = &_1;", "return;"]} and const[1] == hits[0][1],
           f"promoted {name} is not a fieldless enum constant")
    return const[1], const[2]


def discriminant_eq(mir: str, typ: str) -> None:
    """A derived PartialEq on a fieldless enum compares discriminants."""
    hits = [item for item in items(mir) if not item.ctfe and item.name.endswith("::eq")
            and item.params == f"_1: &{typ}, _2: &{typ}"]
    insist(len(hits) == 1, f"one PartialEq for {typ}")
    insist(graph_of(hits[0]) == {"bb0": ["_3 = discriminant((*_1));", "_4 = discriminant((*_2));",
                                         "_0 = Eq(copy _3, copy _4);", "return;"]},
           f"{typ} equality is not discriminant equality")
    insist(not any(item.name.endswith("::ne") and item.params == f"_1: &{typ}, _2: &{typ}"
                   for item in items(mir)), f"custom {typ} inequality")


def show(term) -> str:
    kind = term[0]
    if kind == "param":
        return f"arg{term[1]}:{short(term[2])}"
    if kind == "field":
        return f"{show(term[1])}.{term[2]}"
    if kind == "enum":
        return f"{term[1]}::{term[2]}"
    if kind == "join":
        return "join(" + ",".join(sorted(show(t) for t in term[1])) + ")"
    if len(term) == 1:
        return kind + "()"
    return f"{kind}({show(term[1])})"



SOURCES = {
    "arg2:Qc": "argument",
    "ok(form_qc())": "formed",
    "some(filter(clone(ref(arg3:ProposalMessage.proposal.parent_qc))))": "proposalParent",
    "some(filter(arg3:Status.committed_qc))": "statusCommitted",
    "clone(some(filter(as_ref(ref(arg3:Status.committed_qc)))))": "statusCommitted",
    "some(remove()).entry.commit_qc": "syncEntry",
    "clone(ok(check_recommit()))": "recordParent",
}


def operand(text: str) -> str:
    match = re.fullmatch(r"(?:move|copy) (_\d+)", text)
    insist(match, f"operand {text}")
    return match[1]


def site_block(item: Item, line: str) -> str:
    for name, lines in graph_of(item).items():
        if lines[-1] == line:
            return name
    raise Unsupported("intake MIR: call is not a normal block terminator")


def sites(mir: str, graph):
    commit, install, pqc = [], [], []
    for site in graph[COMMIT]:
        insist(site.args[0] == "copy _1", "commit_height must receive the caller's Core")
        block = site_block(site.item, site.line)
        via = provenance(mir, site.item, operand(site.args[2]), block)
        qc = show(provenance(mir, site.item, operand(site.args[1]), block))
        insist(qc in SOURCES, f"unrecognized QC source {qc} in {site.caller}")
        if via[0] == "enum":
            insist(via[1] == "Via" and via[2] in VIA, f"via {via}")
            arg = f".const .{VIA[via[2]]}"
        else:
            insist(show(via) == "join(Via::Formed,Via::Qc)" and site.caller == ON_QC,
                   f"computed via {show(via)} in {site.caller}")
            arg = ".pqc"
        commit.append((lean_name(site.caller), arg, SOURCES[qc]))
    for site in graph[INSTALL]:
        insist(site.args[0] == "copy _1", "install_commit must receive the caller's Core")
        block = site_block(site.item, site.line)
        qc = show(provenance(mir, site.item, operand(site.args[1]), block))
        insist(qc in SOURCES, f"unrecognized QC source {qc} in {site.caller}")
        install.append((lean_name(site.caller), SOURCES[qc]))
    discriminant_eq(mir, "PqcVia")
    for site in graph[ON_QC]:
        insist(site.args[0] == "copy _1", "on_qc must receive the caller's Core")
        block = site_block(site.item, site.line)
        value = provenance(mir, site.item, operand(site.args[2]), block)
        insist(value[0] == "enum" and value[1] == "PqcVia" and value[2] in PQC, f"PqcVia {value}")
        pqc.append((lean_name(site.caller), PQC[value[2]]))
    return sorted(commit), sorted(install), sorted(pqc)


# ---------------------------------------------------------------- corridors

READS = {
    ("core", "awaiting"): ("awaiting", "Bool"),
    ("core", "height"): ("height", "UInt64"),
    ("core", "tip", "height"): ("tipHeight", "UInt64"),
    ("core", "tip", "block_hash"): ("tipHash", "Nat"),
    ("core", "tip", "result"): ("tipResult", "Nat"),
    ("core", "cfg", "epoch", "*", "id"): ("configEpoch", "Nat"),
    ("entry", "entry", "manifest", "header", "parent_hash"): ("parentHash", "Nat"),
    ("entry", "entry", "manifest", "header", "parent_result"): ("parentResult", "Nat"),
    ("entry", "entry", "manifest", "header", "epoch"): ("headerEpoch", "Nat"),
    ("entry", "entry", "commit_qc", "block_hash"): ("bodyHash", "Nat"),
    ("record", "height"): ("recordHeight", "UInt64"),
    ("record", "parent_commit_qc", "Some", "kind"): ("kind", "VotePool.Kind"),
    ("record", "parent_commit_qc", "Some", "height"): ("qcHeight", "UInt64"),
    ("qc", "kind"): ("kind", "VotePool.Kind"),
}
# The only calls that may take a mutable borrow; each checks the borrowed
# place against the corridor's writable set.
MUTATORS = {
    "BTreeMap::<u64, BufferedSyncEntry>::split_off::<u64>",
    "std::mem::replace::<BTreeMap<u64, BufferedSyncEntry>>",
    "BTreeMap::<u64, BufferedSyncEntry>::remove::<u64>",
}
# Byte accounting of the sync buffer: read only to compute the next value of
# `sync.buffer_bytes`; a `usize` value can reach no guard (comparisons and
# switches accept only `UInt64` and `Bool`).
BOOKKEEPING = {("core", "sync", "buffer_bytes"), ("entry", "charge")}
DOCS = {
    "awaiting": "`Core.awaiting`",
    "halted": "`Core.halted.is_some()`",
    "height": "`Core.height`",
    "tipHeight": "`Core.tip.height`",
    "tipHash": "`Core.tip.block_hash`",
    "tipResult": "`Core.tip.result`",
    "configEpoch": "`Core.cfg.epoch.id`",
    "present": "`sync.buffer.remove(&next)` returned an entry, `next` the first uncommitted height",
    "parentHash": "the entry's `manifest.header.parent_hash`",
    "parentResult": "the entry's `manifest.header.parent_result`",
    "headerEpoch": "the entry's `manifest.header.epoch`",
    "cached": "`cert_cache.contains(&entry.commit_qc.digest(crypto))`",
    "verified": "the `Verifier::verify_qc` result on the installed QC is `Ok`",
    "bodyHash": "the entry's `commit_qc.block_hash`",
    "held": "`blocks.contains_key(&entry.commit_qc.block_hash)`",
    "candidate": "`recommit_candidate(&records, tip.height)` returned a record",
    "recordConfig": "`config(record.height).is_some()`",
    "roundCerts": "`record_has_round_certificates(record)`",
    "roundVerified": "`record_round_certificates_verify(record)`",
    "nextConfig": "`config(tip.height.saturating_add(1))` is present",
    "parentPresent": "`record.parent_commit_qc` is present",
    "kind": "the QC's `kind`",
    "qcHeight": "the record's `parent_commit_qc.height`",
    "contains": "`config(t + 1).epoch.contains(qc.height)`",
    "pqc": "the `PqcVia` argument",
}


SYNC_DOC = """Observations on process_sync_buffer's normal paths from its loop head
to commit_height. The installed QC is the removed entry's `commit_qc`; the
cache lookup, the verifier and the body lookup are on that QC."""
SYNC_DOCS = {"verified": "`Verifier::new(crypto, instance, cfg.epoch.id, cfg.committee).verify_qc(&entry.commit_qc)` is `Ok`"}
RESTORE_DOC = """Observations on restore's normal paths from the tip read after the
record scan to install_commit, with check_recommit inlined. The installed QC is
a clone of the candidate record's `parent_commit_qc`."""
RESTORE_DOCS = {
    "verified": "`Verifier::new(crypto, record.instance, next.epoch.id, next.committee).verify_qc(qc)` is `Ok`, `next` the configuration of `tip.height + 1` and `qc` the record's parent QC",
    "kind": "the record's `parent_commit_qc.kind`",
    "contains": "`next.epoch.contains(qc.height)`",
}


class Trace:
    def __init__(self, env, conds, writes, visited):
        self.env, self.conds, self.writes, self.visited = env, conds, writes, visited

    def fork(self):
        return Trace(dict(self.env), list(self.conds), set(self.writes), set(self.visited))


def negate(value) -> str:
    """The condition of a false branch; a false `!=` is written as `==`."""
    return value[3] if len(value) > 3 else f"!{value[1]}"


def lean(expr, typ):
    return ("lean", expr, typ)


class Corridor:
    """Symbolic normal-path execution from a cut block to one call terminator."""

    def __init__(self, mir, item, start, target, roots, writable=(), inline=()):
        self.mir, self.item, self.start = mir, item, start
        self.graph = graph_of(item)
        self.target = target
        self.roots = roots
        self.writable = set(writable)
        self.inline = dict(inline)
        self.types = local_types(item)
        self.reach = self.reaching()
        self.reads: dict[str, str] = {}

    def reaching(self):
        if self.target is None:
            return set(self.graph)
        preds = {n: set() for n in self.graph}
        for n, lines in self.graph.items():
            for s in successors(lines[-1]):
                preds[s].add(n)
        found, todo = {self.target}, [self.target]
        while todo:
            for p in preds[todo.pop()]:
                if p not in found:
                    found.add(p)
                    todo.append(p)
        return found

    # -- places
    def place(self, path, text):
        text = text.strip()
        if re.fullmatch(r"_\d+", text):
            value = path.env.get(text)
            if value is not None and value[0] == "obj":
                return value[1]
            return (("local", text),)
        deref = re.fullmatch(r"\(\*(_\d+)\)", text)
        if deref:
            value = path.env.get(deref[1])
            insist(value is not None and value[0] in ("ref", "mref"), f"dereference of {deref[1]}")
            return value[1]
        down = re.fullmatch(r"\(\((.+) as (\w+)\)\.0: (.+)\)", text)
        if down:
            base = self.place(path, down[1])
            value = self.load(path, base)
            if value[0] == "variant":
                insist(value[1] == down[2] and value[2] is not None, f"downcast {down[2]} of {value[1]}")
                inner = value[2]
                return inner[1] if inner[0] == "obj" else (("value", inner),)
            return base + ((down[2], short(down[3])),)
        field = re.fullmatch(r"\((.+)\.(\d+): (.+)\)", text)
        if field:
            base = self.place(path, field[1])
            owner = base[-1][1] if len(base[-1]) > 1 else None
            names = layouts(self.mir).get(owner or "")
            insist(names and int(field[2]) in names, f"field {field[2]} of {owner} in {text}")
            return base + ((names[int(field[2])], short(field[3])),)
        raise Unsupported(f"intake MIR: unsupported place {text}")

    @staticmethod
    def key(place):
        return tuple(segment[0] for segment in place)

    def load(self, path, place):
        if place[0][0] == "local":
            insist(len(place) == 1 and place[0][1] in path.env, f"read of unset {place}")
            return path.env[place[0][1]]
        if place[0][0] == "value":
            return place[0][1]
        if self.key(place) in BOOKKEEPING:
            return ("lean", "bytes", "usize")
        name = READS.get(self.key(place))
        if name:
            self.reads[name[0]] = name[1]
            return lean("r." + name[0], name[1])
        return ("obj", place)

    def write(self, path, place):
        key = self.key(place)
        if place[0][0] == "local":
            # A partial write makes the whole local unreadable afterwards.
            path.env.pop(place[0][1], None)
            return
        insist(key in self.writable, f"write to {'.'.join(key)}")
        path.writes.add(key)

    # -- operands and rvalues
    def operand(self, path, text):
        text = text.strip()
        const = re.fullmatch(r"const (true|false)", text)
        if const:
            return ("const", const[1] == "true")
        number = re.fullmatch(r"const (\d+)_(u64|usize)", text)
        if number:
            return ("const", int(number[1]))
        promoted = re.fullmatch(r"const (.+::promoted\[\d+\])", text)
        if promoted:
            typ, variant = promoted_enum(self.mir, self.item, promoted[1])
            return ("enumref", typ, variant)
        closure = re.fullmatch(r"const ZeroSized: \{closure@([^}]+)\}", text)
        if closure:
            return ("closure", closure[1])
        align = re.fullmatch(r"const <[\w:]+ as std::mem::SizedTypeProperties>::ALIGN", text)
        if align:
            return ("tok", "align")
        moved = re.fullmatch(r"(?:move|copy) (.+)", text)
        insist(moved, f"operand {text}")
        place = self.place(path, moved[1])
        if place[-1][0] != "local" and len(place[-1]) > 1 and place[-1][1] == "Box":
            return ("box", place)
        return self.load(path, place)

    def rvalue(self, path, rhs, dst):
        if rhs.startswith("no_retag "):
            return self.rvalue(path, rhs.removeprefix("no_retag "), dst)
        if re.fullmatch(r"(?:move|copy) .+|const .+", rhs) and not re.search(r" \((?:BoxDerefTransmute|PtrToPtr|Transmute)\)$", rhs):
            return self.operand(path, rhs)
        ref = re.fullmatch(r"&(mut )?(.+)", rhs)
        if ref:
            place = self.place(path, ref[2])
            return ("mref" if ref[1] else "ref", place)
        disc = re.fullmatch(r"discriminant\((.+)\)", rhs)
        if disc:
            value = self.load(path, self.place(path, disc[1]))
            insist(value[0] == "variant", f"discriminant of a non-variant {value[0]}")
            return ("const", {"None": 0, "Some": 1, "Ok": 0, "Err": 1, "Continue": 0, "Break": 1}[value[1]])
        enum = re.fullmatch(r"(Via|PqcVia|HaltReason|VoteKind)::(\w+)", rhs)
        if enum:
            return ("enum", enum[1], enum[2])
        some = re.fullmatch(r"std::option::Option::<u64>::Some\((.+)\)", rhs)
        if some:
            value = self.operand(path, some[1])
            insist(value[0] == "lean" and value[2] == "UInt64", "Some of a non-u64")
            return lean(f"(some {value[1]})", "Option UInt64")
        cast = re.fullmatch(r"copy (.+) as (.+) \((BoxDerefTransmute|PtrToPtr|Transmute)\)", rhs)
        if cast:
            if cast[3] == "BoxDerefTransmute":
                source = re.fullmatch(r"\((_\d+)\.0: std::ptr::Unique<(.+)>\)", cast[1])
                insist(source and cast[2] == "*const " + source[2], f"box cast {rhs}")
                value = path.env.get(source[1])
                insist(value is not None and value[0] == "box", "box dereference of a non-box")
                return ("ref", value[1] + (("*", short(source[2].replace("dyn ", ""))),))
            value = self.operand(path, "copy " + cast[1])
            insist(value[0] in ("ref", "tok"), f"pointer cast of {value[0]}")
            return ("tok", "address")
        binary = re.fullmatch(r"(Eq|Ne|Lt|Le|Gt|Ge|Sub|BitAnd)\((.+), (.+)\)", rhs)
        if binary:
            left, right = self.operand(path, binary[2]), self.operand(path, binary[3])
            if "tok" in (left[0], right[0]) and binary[1] in ("Sub", "BitAnd", "Eq"):
                return ("tok", "check")
            insist(left[0] == right[0] == "lean" and left[2] == right[2] == "UInt64"
                   and binary[1] in ("Eq", "Ne", "Lt", "Le", "Gt", "Ge"), f"comparison {rhs}")
            symbol = {"Eq": "==", "Ne": "!=", "Lt": "<", "Le": "≤", "Gt": ">", "Ge": "≥"}[binary[1]]
            if symbol in ("<", "≤", ">", "≥"):
                return lean(f"(decide ({left[1]} {symbol} {right[1]}))", "Bool")
            if symbol == "!=":
                return ("lean", f"({left[1]} != {right[1]})", "Bool", f"({left[1]} == {right[1]})")
            return lean(f"({left[1]} {symbol} {right[1]})", "Bool")
        unary = re.fullmatch(r"Not\((.+)\)", rhs)
        if unary:
            value = self.operand(path, unary[1])
            insist(value[0] == "tok", "boolean negation outside pointer checks")
            return ("tok", "check")
        raise Unsupported(f"intake MIR: unsupported rvalue {rhs}")

    # -- calls
    def arg(self, path, text):
        return self.operand(path, text)

    def deref_arg(self, path, text):
        value = self.arg(path, text)
        insist(value[0] in ("ref", "mref"), f"expected a reference, got {value[0]}")
        return value[1]

    def observe(self, name, typ="Bool"):
        self.reads[name] = typ
        return lean("r." + name, typ)

    def boolfork(self, path, value, yes, no):
        """Fork on a symbolic boolean."""
        if value[0] == "const":
            return [(yes if value[1] else no, [])]
        insist(value[0] == "lean" and value[2] == "Bool", "fork on a non-boolean")
        return [(yes, [value[1]]), (no, [negate(value)])]

    def call(self, path, callee, args):
        mutable = [a for a in args if self.arg(path, a)[0] == "mref"]
        insist(not mutable or callee in MUTATORS, f"call with a mutable borrow: {callee}")
        key = [self.key(self.deref_arg(path, a)) if self.arg(path, a)[0] in ("ref", "mref") else None
               for a in args]
        core_ref = ("core",)
        if callee == "machine::sync::<impl Core>::next_height":
            insist(key == [core_ref], "next_height receiver")
            next_height(self.mir)
            self.reads["tipHeight"] = "UInt64"
            return [(lean("(TipWindow.sat r.tipHeight 1)", "UInt64"), [])]
        if callee == "std::option::Option::<HaltReason>::is_some":
            insist(key == [("core", "halted")], "halt state read")
            return [(self.observe("halted"), [])]
        if callee in ("BTreeMap::<u64, BufferedSyncEntry>::split_off::<u64>",
                      "std::mem::replace::<BTreeMap<u64, BufferedSyncEntry>>"):
            insist(self.arg(path, args[0])[0] == "mref" and key[0] == ("core", "sync", "buffer"),
                   "sync buffer split")
            self.write(path, self.deref_arg(path, args[0]))
            return [(("opaque", "buffer"), [])]
        if callee in ("BTreeMap::<u64, BufferedSyncEntry>::values",
                      "<std::collections::btree_map::Values<'_, u64, BufferedSyncEntry> as Iterator>::map::"
                      "<usize, {closure@crates/iroha_sumeragi/src/machine/sync.rs:425:51: 425:61}>",
                      "<std::iter::Map<std::collections::btree_map::Values<'_, u64, BufferedSyncEntry>, "
                      "{closure@crates/iroha_sumeragi/src/machine/sync.rs:425:51: 425:61}> as Iterator>::sum::<usize>",
                      "core::num::<impl usize>::saturating_sub"):
            for a in args:
                value = self.arg(path, a)
                insist(value[0] in ("opaque", "lean", "const", "ref", "closure") and (value[0] != "ref" or
                       value[1][0][0] == "local"), f"bookkeeping argument {value[0]}")
                insist(value[0] != "lean" or value[2] == "usize", "bookkeeping on a guarded read")
            return [(("lean", "bytes", "usize"), [])]
        if callee == "BTreeMap::<u64, BufferedSyncEntry>::remove::<u64>":
            insist(self.arg(path, args[0])[0] == "mref" and key[0] == ("core", "sync", "buffer"),
                   "sync buffer removal")
            heightkey = self.load(path, self.deref_arg(path, args[1]))
            insist(heightkey == lean("(TipWindow.sat r.tipHeight 1)", "UInt64"), "removed height")
            self.write(path, self.deref_arg(path, args[0]))
            flag = self.observe("present")
            entry = (("entry", "BufferedSyncEntry"),)
            return [(("variant", "Some", ("obj", entry)), [flag[1]]), (("variant", "None", None), [negate(flag)])]
        if callee in ("<Hash32 as PartialEq>::eq", "<EpochId as PartialEq>::eq"):
            derived_eq(callee[1:].split(" ", 1)[0])
            left = self.load(path, self.deref_arg(path, args[0]))
            right = self.load(path, self.deref_arg(path, args[1]))
            insist(left[0] == right[0] == "lean" and left[2] == right[2] == "Nat", f"{callee} operands")
            return [(lean(f"({left[1]} == {right[1]})", "Bool"), [])]
        if callee == "Qc::digest":
            insist(key[1] == ("core", "crypto", "*"), "digest backend")
            return [(("digest", self.deref_arg(path, args[0])), [])]
        if callee == "CertCache::contains":
            insist(key[0] == ("core", "cert_cache"), "certificate cache")
            digest = self.load(path, self.deref_arg(path, args[1]))
            insist(digest[0] == "digest" and self.key(digest[1]) == ("entry", "entry", "commit_qc"),
                   "cache lookup of a different QC")
            return [(self.observe("cached"), [])]
        if callee == "Verifier::<'_>::new":
            insist(key[0] == ("core", "crypto", "*"), "verifier backend")
            return [(("verifier", key[1], key[2], key[3]), [])]
        if callee == "Verifier::<'_>::verify_qc":
            verifier = self.load(path, self.deref_arg(path, args[0]))
            insist(verifier[0] == "verifier", "verify_qc receiver")
            return [(("verify", verifier[1:], key[1]), [])]
        if callee == "std::result::Result::<(), CertError>::is_ok":
            result = self.load(path, self.deref_arg(path, args[0]))
            insist(result[0] == "verify", "is_ok of a non-verification")
            expected = {
                ("entry", "entry", "commit_qc"): (("core", "instance"), ("core", "cfg", "epoch", "*", "id"),
                                                   ("core", "cfg", "committee")),
                ("record", "parent_commit_qc", "Some"): (("record", "instance"), ("nextcfg", "epoch", "*", "id"),
                                                         ("nextcfg", "committee")),
            }
            insist(expected.get(result[2]) == result[1], f"verification of {result[2]} under {result[1]}")
            return [(self.observe("verified"), [])]
        if callee == "BTreeMap::<Hash32, AvailableBody>::contains_key::<Hash32>":
            insist(key[0] == ("core", "blocks"), "body store")
            hashkey = self.load(path, self.deref_arg(path, args[1]))
            insist(hashkey == lean("r.bodyHash", "Nat"), "body lookup of a different hash")
            return [(self.observe("held"), [])]
        if callee == "<std::vec::Vec<std::option::Option<SafetyRecord>> as Deref>::deref":
            insist(self.deref_arg(path, args[0]) == (("local", self.roots["records"]),), "records vector")
            return [(("slice", "records"), [])]
        if callee == "recommit_candidate":
            insist(self.arg(path, args[0]) == ("slice", "records"), "candidate records")
            insist(self.arg(path, args[1]) == lean("r.tipHeight", "UInt64"), "candidate tip")
            flag = self.observe("candidate")
            record = ("ref", (("record", "SafetyRecord"),))
            return [(("variant", "Some", record), [flag[1]]), (("variant", "None", None), [negate(flag)])]
        if callee == "Core::config":
            insist(key[0] == core_ref, "config receiver")
            height = self.arg(path, args[1])
            if height == lean("r.recordHeight", "UInt64"):
                flag, payload = self.observe("recordConfig"), ("ref", (("recordcfg", "HeightConfig"),))
            elif height == lean("(TipWindow.sat r.tipHeight 1)", "UInt64"):
                flag, payload = self.observe("nextConfig"), ("ref", (("nextcfg", "HeightConfig"),))
            else:
                raise Unsupported(f"intake MIR: config lookup at {height}")
            return [(("variant", "Some", payload), [flag[1]]), (("variant", "None", None), [negate(flag)])]
        if callee == "std::option::Option::<&HeightConfig>::is_some":
            value = self.load(path, self.deref_arg(path, args[0]))
            insist(value[0] == "variant", "is_some of an unknown option")
            return [(("const", value[1] == "Some"), [])]
        if callee == "restart::<impl Core>::record_has_round_certificates":
            insist(key == [("record",)], "round certificate presence")
            return [(self.observe("roundCerts"), [])]
        if callee == "restart::<impl Core>::record_round_certificates_verify":
            insist(key == [core_ref, ("record",)], "round certificate verification")
            return [(self.observe("roundVerified"), [])]
        if callee == "core::num::<impl u64>::saturating_add":
            insist(self.arg(path, args[0]) == lean("r.tipHeight", "UInt64") and
                   self.arg(path, args[1]) == ("const", 1), "next height")
            return [(lean("(TipWindow.sat r.tipHeight 1)", "UInt64"), [])]
        if callee == "core::num::<impl u64>::checked_add":
            insist(self.arg(path, args[0]) == lean("r.tipHeight", "UInt64") and
                   self.arg(path, args[1]) == ("const", 1), "checked next height")
            return [(lean("(AppliedNotice.ahead r.tipHeight 1)", "Option UInt64"), [])]
        if callee == "<std::option::Option<u64> as PartialEq>::eq":
            left = self.load(path, self.deref_arg(path, args[0]))
            right = self.load(path, self.deref_arg(path, args[1]))
            insist(left[0] == right[0] == "lean" and left[2] == right[2] == "Option UInt64", "option equality")
            return [(lean(f"({left[1]} == {right[1]})", "Bool"), [])]
        if callee == "<VoteKind as PartialEq>::eq":
            left = self.load(path, self.deref_arg(path, args[0]))
            right = self.arg(path, args[1])
            insist(left[0] == "lean" and left[2] == "VotePool.Kind" and right[0] == "enumref"
                   and right[1] == "VoteKind" and right[2] in ("Prepare", "Commit"), "kind comparison")
            discriminant_eq(self.mir, "VoteKind")
            return [(lean(f"({left[1]} == .{right[2].lower()})", "Bool"), [])]
        if callee == "<PqcVia as PartialEq>::eq":
            left = self.load(path, self.deref_arg(path, args[0]))
            right = self.arg(path, args[1])
            insist(left == lean("r.pqc", "PqcVia") and right[0] == "enumref" and right[1] == "PqcVia"
                   and right[2] in PQC, "PqcVia comparison")
            discriminant_eq(self.mir, "PqcVia")
            return [(lean(f"(r.pqc == .{PQC[right[2]]})", "Bool"), [])]
        if callee == "EpochConfig::contains":
            insist(key[0] == ("nextcfg", "epoch", "*"), "epoch interval")
            insist(self.arg(path, args[1]) == lean("r.qcHeight", "UInt64"), "epoch interval height")
            return [(self.observe("contains"), [])]
        if callee == "std::option::Option::<Qc>::as_ref":
            insist(key[0] == ("record", "parent_commit_qc"), "parent QC")
            flag = self.observe("parentPresent")
            inner = ("ref", self.deref_arg(path, args[0]) + (("Some", "Qc"),))
            return [(("variant", "Some", inner), [flag[1]]), (("variant", "None", None), [negate(flag)])]
        if callee == "std::option::Option::<&Qc>::ok_or::<HaltReason>":
            value, err = self.arg(path, args[0]), self.arg(path, args[1])
            insist(value[0] == "variant" and err[0] == "enum", "ok_or operands")
            return [(("variant", "Ok", value[2]) if value[1] == "Some" else ("variant", "Err", err), [])]
        if callee == "<std::result::Result<&Qc, HaltReason> as Try>::branch":
            value = self.arg(path, args[0])
            insist(value[0] == "variant" and value[1] in ("Ok", "Err"), "branch operand")
            return [(("variant", "Continue", value[2]) if value[1] == "Ok" else ("variant", "Break", value), [])]
        if callee == ("<std::result::Result<&Qc, HaltReason> as FromResidual<std::result::Result<"
                      "Infallible, HaltReason>>>::from_residual"):
            value = self.arg(path, args[0])
            insist(value[0] == "variant" and value[1] == "Err", "residual")
            return [(value, [])]
        if callee == "core::bool::<impl bool>::then_some::<&Qc>":
            flag, value = self.arg(path, args[0]), self.arg(path, args[1])
            return self.boolfork(path, flag, ("variant", "Some", value), ("variant", "None", None))
        if callee == "<Qc as Clone>::clone":
            return [(("clone", self.deref_arg(path, args[0])), [])]
        if callee in self.inline:
            return self.inline_call(path, callee, args)
        raise Unsupported(f"intake MIR: unsupported call {callee}")

    def inline_call(self, path, callee, args):
        item = self.inline[callee]
        params = re.findall(r"(_\d+): ", item.params)
        insist(len(params) == len(args), f"arity of {callee}")
        env = {p: self.arg(path, a) for p, a in zip(params, args)}
        nested = Corridor(self.mir, item, "bb0", None, self.roots)
        results = []
        for sub in nested.paths(Trace(env, [], set(), set())):
            results.append((sub.env["_0"], sub.conds))
        self.reads.update(nested.reads)
        return results

    # -- execution
    def statement(self, path, line):
        if re.fullmatch(r"Storage(?:Live|Dead)\(_\d+\);", line):
            return
        assign = re.fullmatch(r"(.+?) = (.+);", line)
        insist(assign, f"statement {line}")
        lhs, rhs = assign[1], assign[2]
        if re.fullmatch(r"_\d+", lhs):
            path.env[lhs] = self.rvalue(path, rhs, lhs)
            return
        place = self.place(path, lhs)
        self.write(path, place)
        self.rvalue(path, rhs, None)

    def paths(self, initial):
        done, stack = [], [(self.start, initial)]
        while stack:
            name, path = stack.pop()
            insist(name in self.graph, f"missing block {name}")
            insist(name not in path.visited, f"cycle through {name} inside the corridor")
            path.visited.add(name)
            lines = self.graph[name]
            for line in lines[:-1]:
                self.statement(path, line)
            end = lines[-1]
            for nxt, extra, value in self.terminator(path, name, end):
                if nxt == "DONE":
                    path.env["_0"] = value
                    done.append(path)
                    continue
                if nxt == "TARGET":
                    branch = path.fork()
                    branch.conds += extra
                    branch.env["__call"] = value
                    done.append(branch)
                    continue
                if nxt == self.start or nxt not in self.reach:
                    continue
                branch = path.fork()
                branch.conds += extra
                if isinstance(value, tuple) and value and value[0] == "assign":
                    branch.env[value[1]] = value[2]
                stack.append((nxt, branch))
        return done

    def terminator(self, path, name, end):
        if end == "return;":
            insist(self.target is None, "return inside a call corridor")
            return [("DONE", [], path.env.get("_0"))]
        if end == "unreachable;":
            return []
        jump = re.fullmatch(r"goto -> (bb\d+);", end)
        if jump:
            return [(jump[1], [], None)]
        switch = re.fullmatch(r"switchInt\((?:move|copy) (_\d+)\) -> \[(.+)\];", end)
        if switch:
            arms = dict(arm.split(": ") for arm in switch[2].split(", "))
            insist("otherwise" in arms, "switch without default")
            value = path.env.get(switch[1])
            insist(value is not None, f"switch on unset {switch[1]}")
            if value[0] == "const":
                key = str(int(value[1]))
                return [(arms.get(key, arms["otherwise"]), [], None)]
            insist(value[0] == "lean" and value[2] == "Bool" and set(arms) == {"0", "otherwise"},
                   f"switch on {value}")
            if arms["0"] == arms["otherwise"]:
                return [(arms["0"], [], None)]
            return [(arms["otherwise"], [value[1]], None), (arms["0"], [negate(value)], None)]
        assertion = re.fullmatch(r'assert\(copy (_\d+), "(misaligned pointer dereference: address must be a '
                                 r'multiple of \{\} but is \{\}|null reference produced)"(?:, .+)?\) -> '
                                 r'\[success: (bb\d+), unwind unreachable\];', end)
        if assertion:
            insist(path.env.get(assertion[1]) == ("tok", "check"), "assertion on a non-pointer check")
            return [(assertion[3], [], None)]
        drop = re.fullmatch(r"drop\((.+)\)" + NORMAL, end)
        if drop:
            place = self.place(path, drop[1])
            insist(place[0][0] in ("local", "entry", "value"), f"drop of {place}")
            return [(drop[2], [], None)]
        tail = re.fullmatch(r"(_\d+) = (.+)" + NORMAL, end)
        call = split_call(tail[2]) if tail else None
        insist(call, f"terminator {end}")
        dst, nxt = tail[1], tail[3]
        callee, args = call
        if name == self.target:
            return [("TARGET", [], (callee, [self.arg(path, a) for a in args]))]
        out = []
        for value, extra in self.call(path, callee, args):
            out.append((nxt, extra, ("assign", dst, value)))
        return out


@lru_cache(maxsize=1)
def crate_sources() -> dict[Path, str]:
    return {path: mask_rust_comments(path.read_text(encoding="utf-8"))
            for path in sorted((ROOT / "crates/iroha_sumeragi/src").rglob("*.rs"))}


@lru_cache(maxsize=None)
def derived_eq(name: str) -> None:
    """`name` derives PartialEq and the crate has no hand-written equality for
    it, so its `eq` is equality of the value the Lean projection names."""
    sources = crate_sources()
    decls = []
    for text in sources.values():
        for hit in re.finditer(r"^pub struct " + re.escape(name) + r"\b", text, re.M):
            attrs = []
            for line in reversed(text[:hit.start()].rstrip("\n").split("\n")):
                if not re.match(r"\s*(#\[|[\w, ]+\)?\]?$|\)\]$)", line):
                    break
                attrs.append(line)
            decls.append(" ".join(reversed(attrs)))
    insist(len(decls) == 1, f"one declaration of {name}")
    insist(re.search(r"#\[derive\([^\]]*\bPartialEq\b", decls[0], re.S), f"{name} does not derive PartialEq")
    manual = re.compile(r"\bimpl\b[^{;]*\bPartialEq\b[^{;]*\bfor\s+(?:\w+::)*" + re.escape(name) + r"\b")
    insist(not any(manual.search(text) for text in sources.values()), f"hand-written PartialEq for {name}")


@lru_cache(maxsize=2)
def next_height(mir: str) -> None:
    item = resolve(mir, "machine::sync::<impl Core>::next_height")
    core, tip = layouts(mir)["Core"], layouts(mir)["Tip"]
    c = {v: k for k, v in core.items()}["tip"]
    t = {v: k for k, v in tip.items()}["height"]
    insist(graph_of(item) == {
        "bb0": [f"_2 = copy (((*_1).{c}: machine::Tip).{t}: u64);",
                "_0 = core::num::<impl u64>::saturating_add(move _2, const 1_u64) -> [return: bb1, unwind continue];"],
        "bb1": ["return;"]}, "next_height is not tip.height.saturating_add(1)")


def only(found):
    insist(len(found) == 1, "ambiguous corridor call site")
    return found[0]


def on_qc_corridor(mir):
    item = resolve(mir, ON_QC)
    graph = graph_of(item)
    target = only([n for n, ls in graph.items() if f"= {COMMIT}(" in ls[-1]])
    corridor = Corridor(mir, item, "bb0", target, {})
    env = {"_1": ("mref", (("core", "Core"),)), "_2": ("obj", (("qc", "Qc"),)), "_3": lean("r.pqc", "PqcVia")}
    corridor.reads["pqc"] = "PqcVia"
    results = []
    for path in corridor.paths(Trace(env, [], set(), set())):
        callee, args = path.env["__call"]
        insist(callee == COMMIT and args[0] == ("mref", (("core", "Core"),)), "on_qc call")
        insist(args[1] == ("obj", (("qc", "Qc"),)), "on_qc forwards a different QC")
        insist(args[2][0] == "enum" and args[2][1] == "Via", "on_qc via")
        results.append((path.conds, VIA[args[2][2]]))
    return corridor, results


def sync_corridor(mir):
    item = resolve(mir, "machine::sync::<impl Core>::process_sync_buffer")
    graph = graph_of(item)
    target = only([n for n, ls in graph.items() if f"= {COMMIT}(" in ls[-1]])
    entry = graph["bb0"]
    insist(entry[-1] == "goto -> bb1;" and all(re.fullmatch(r"_\d+ = const false;", s) for s in entry[:-1]),
           "process_sync_buffer entry")
    insist("bb1" in dominators(graph)[target], "loop head does not dominate the sync call")
    corridor = Corridor(mir, item, "bb1", target, {}, writable=[("core", "sync", "buffer"),
                                                               ("core", "sync", "buffer_bytes")])
    results = []
    for path in corridor.paths(Trace({"_1": ("mref", (("core", "Core"),))}, [], set(), set())):
        callee, args = path.env["__call"]
        insist(callee == COMMIT and args[0] == ("mref", (("core", "Core"),)), "sync call")
        insist(args[1] == ("obj", (("entry", "BufferedSyncEntry"), ("entry", "SyncEntry"), ("commit_qc", "Qc"))),
               "sync installs a QC other than the verified entry QC")
        insist(args[2] == ("enum", "Via", "Sync"), "sync via")
        results.append((path.conds, "sync"))
    return corridor, results


def restore_corridor(mir):
    item = resolve(mir, "restart::<impl Core>::restore")
    graph = graph_of(item)
    target = only([n for n, ls in graph.items() if f"= {INSTALL}(" in ls[-1]])
    records = re.findall(r"debug records => (_\d+);", item.body)
    insist(len(records) == 1, "restore records local")
    tip = {v: k for k, v in layouts(mir)["Core"].items()}["tip"]
    height = {v: k for k, v in layouts(mir)["Tip"].items()}["height"]
    cut = only([n for n, ls in graph.items()
                if ls and ls[0] == f"_25 = copy (((*_1).{tip}: machine::Tip).{height}: u64);"])
    insist(cut in dominators(graph)[target], "tip read does not dominate the recommit")
    check = only([i for i in items(mir) if not i.ctfe and i.name == "check_recommit"])
    corridor = Corridor(mir, item, cut, target, {"records": records[0]},
                        inline={"check_recommit": check})
    corridor_env = {"_1": ("mref", (("core", "Core"),))}
    results = []
    for path in corridor.paths(Trace(corridor_env, [], set(), set())):
        callee, args = path.env["__call"]
        insist(callee == INSTALL and args[0] == ("mref", (("core", "Core"),)), "recommit call")
        insist(args[1] == ("clone", (("record", "SafetyRecord"), ("parent_commit_qc", "Option"), ("Some", "Qc"))),
               "recommit installs a QC other than the record's parent QC")
        results.append((path.conds, None))
    return corridor, results


# ---------------------------------------------------------------- Lean output

def conj(conds):
    return " && ".join(conds) if conds else "true"


def reads_structure(name, corridor, results, extra_doc, docs=None):
    docs = {**DOCS, **(docs or {})}
    used = []
    text = " ".join(" ".join(conds) for conds, _ in results)
    for field, typ in corridor.reads.items():
        if re.search(r"\br\." + field + r"\b", text) and field not in [u for u, _ in used]:
            used.append((field, typ))
    order = {}
    for i, f in enumerate(re.findall(r"\br\.(\w+)", text)):
        order.setdefault(f, i)
    used.sort(key=lambda u: order[u[0]])
    lines = [f"/-- {extra_doc} -/", f"structure {name} where"]
    for field, typ in used:
        lines.append(f"  /-- {docs[field]} -/")
        lines.append(f"  {field} : {typ}")
    lines.append("  deriving DecidableEq, Repr")
    return "\n".join(lines)


def program(mir: str) -> str:
    graph = call_graph(mir)
    commit, install, pqc = sites(mir, graph)
    names = {call: lean_name(call) for call in graph}
    insist(len(set(names.values())) == len(names), "method names on the intake graph are not unique")
    order = sorted(graph, key=lambda c: (c not in ROOTS, names[c]))
    edges = sorted({(names[s.caller], names[callee]) for callee, ss in graph.items() for s in ss})
    served, maintained = [], []
    for callee, ss in graph.items():
        for s in ss:
            if s.caller == "Core::handle" and callee != "Core::finish_call":
                insist(callee in DISPATCH_CALLS, f"Core::handle calls an unserved {callee}")
                served.append((names[callee], DISPATCH_CALLS[callee]))
            if s.caller == "Core::finish_call":
                insist(callee in DISPATCH_FINISH, f"finish_call calls an unmodelled {callee}")
                maintained.append((names[callee], DISPATCH_FINISH[callee]))
    qc_corridor, qc_paths = on_qc_corridor(mir)
    sync, sync_paths = sync_corridor(mir)
    restore, restore_paths = restore_corridor(mir)
    variants = [PQC[v] for v in rust_variants("crates/iroha_sumeragi/src/machine/mod.rs", "enum PqcVia", set(PQC))]

    def pairs(xs):
        return "[" + ",\n    ".join(xs) + "]"

    fn_lines = "\n".join(f"  | {names[c]}" for c in order)
    on_qc = "\n  else ".join(f"if {conj(conds)} then some .{via}" for conds, via in qc_paths) + "\n  else none"
    vias = {via for _, via in sync_paths}
    insist(vias == {"sync"}, "sync corridor via")
    sync_reach = "\n  || ".join(f"({conj(conds)})" for conds, _ in sync_paths)
    restore_reach = "\n  || ".join(f"({conj(conds)})" for conds, _ in restore_paths)
    return f"""import Sumeragi.CommitInstall
import Sumeragi.AppliedNotice
import Sumeragi.TipWindow
import Sumeragi.DispatchSemantics

/-! Generated from production rustc MIR by sumeragi_intake_mir.py. -/
namespace Sumeragi.CompiledIntake

/-- Reducer functions on a call chain from a public entry to commit_height or
install_commit. -/
inductive Fn where
{fn_lines}
  deriving DecidableEq, Repr

/-- The constructors of `Fn`, in declaration order. -/
def functions : List Fn := [{", ".join("." + names[c] for c in order)}]

/-- Every direct call between those functions (caller, callee). -/
def calls : List (Fn × Fn) := {pairs(f"(.{a}, .{b})" for a, b in edges)}

/-- The only public functions on the graph and its only roots. -/
def roots : List Fn := [{", ".join("." + names[r] for r in ROOTS)}]

/-- Callees of Core::handle and the dispatcher event that invokes them. -/
def served : List (Fn × CompiledDispatch.EventTag) := {pairs(f"(.{a}, .{b})" for a, b in sorted(served))}

/-- Callees of Core::finish_call and their maintenance step. -/
def maintained : List (Fn × CompiledDispatch.Maintenance) := {pairs(f"(.{a}, .{b})" for a, b in sorted(maintained))}

inductive PqcVia where
{chr(10).join("  | " + v for v in variants)}
  deriving DecidableEq, Repr

/-- The origin of the QC argument at a call site. -/
inductive Source where
  | argument | formed | proposalParent | statusCommitted | syncEntry | recordParent
  deriving DecidableEq, Repr

/-- The via argument of commit_height: a constant, or the choice compiled in
`onQcCall` from on_qc's own PqcVia argument. -/
inductive Arg where
  | const (via : CommitInstall.Via)
  | pqc
  deriving DecidableEq, Repr

structure CommitSite where
  caller : Fn
  via : Arg
  source : Source
  deriving DecidableEq, Repr

/-- Every call site of commit_height. -/
def commitSites : List CommitSite := {pairs(f"⟨.{a}, {b}, .{c}⟩" for a, b, c in commit)}

/-- Every call site of install_commit. -/
def installSites : List (Fn × Source) := {pairs(f"(.{a}, .{b})" for a, b in install)}

/-- Every call site of on_qc and its PqcVia argument. -/
def pqcCalls : List (Fn × PqcVia) := {pairs(f"(.{a}, .{b})" for a, b in pqc)}

{reads_structure("OnQcReads", qc_corridor, qc_paths, "Inputs of on_qc's normal paths to commit_height.")}

/-- The via on_qc passes to commit_height with its QC argument unchanged, or
`none` when no normal path reaches that call. -/
def onQcCall (r : OnQcReads) : Option CommitInstall.Via :=
  {on_qc}

{reads_structure("SyncReads", sync, sync_paths, SYNC_DOC, SYNC_DOCS)}

/-- A normal path from the loop head reaches `commit_height(entry.commit_qc, Via::Sync)`. -/
def syncReaches (r : SyncReads) : Bool :=
  {sync_reach}

{reads_structure("RestoreReads", restore, restore_paths, RESTORE_DOC, RESTORE_DOCS)}

/-- A normal path from the tip read reaches `install_commit(record.parent_commit_qc.clone())`. -/
def restoreReaches (r : RestoreReads) : Bool :=
  {restore_reach}

end Sumeragi.CompiledIntake
"""


def rust_variants(path: str, item: str, expected: set[str]) -> list[str]:
    source = mask_rust_comments((ROOT / path).read_text(encoding="utf-8"))
    match = re.search(r"\b" + re.escape(item) + r"\s*\{([^{}]*)\}", source)
    insist(match, f"{item} source")
    names = [re.sub(r"#\[[^\]]*\]", "", s).strip() for s in match[1].split(",")]
    names = [n for n in names if n]
    insist(len(names) == len(expected) and set(names) == expected and all(re.fullmatch(r"\w+", n) for n in names),
           f"unexpected variants of {item}")
    return names


generate = program


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path, help="use retained reducer library MIR")
    args = parser.parse_args(argv)
    try:
        source = args.mir.read_text(encoding="utf-8") if args.mir else mir_reader.compile_mir()
        expected = program(source)
        previous = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else None
        if args.write:
            if expected != previous:
                OUTPUT.write_text(expected, encoding="utf-8")
        elif expected != previous:
            raise Unsupported("generated CompiledIntakeProgram.lean differs")
    except Unsupported as error:
        print(error)
        return 1
    print("compiled intake program matches reducer MIR")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
