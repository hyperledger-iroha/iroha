#!/usr/bin/env python3
"""List the profile-dependent MIR sites in every item the Sumeragi translators read.

Every compiled Sumeragi result is checked against MIR emitted with
`-Copt-level=0 -Cdebug-assertions=yes -Coverflow-checks=yes`. A release build
turns overflow checks, debug assertions and the compiler's UB checks off. On an
input where the dev build stops at such a check, the compiled theorems (which
cover normal returns) say nothing, while the release build continues.

The item set is not a hand-written list. The script runs every translator
registered in `sumeragi_reducer_refinement.programs` (each imported translator
module and each `SimpleNamespace` program such a module exposes, such as
`verifier.tc`; every one must run exactly once at top level and the produced
outputs must be exactly theirs; a translator that runs another's checks reads
those bodies too) on a recording copy of the MIR. A slice of it is recorded as read
when a translator inspects its text (a str method or operator other than `len`
and hashing, a `re` function, or a compiled pattern's method), so an index pass
that slices every body and inspects a few records only those few. Lines of the
whole text (`splitlines`) and `re` match groups taken from it are slices too. A
call stack that inspects at least 90% of the crate's function bodies is a
whole-crate text search; its reads are not attributed. A stack that searches the
whole text itself (`in`, `find`, a `re` call over it, a copy) is listed with its
operations. Both sets are pinned and checked, and a translator that inspects no
recorded text fails. The shared `method` and `blocks` helpers of `sumeragi_reducer_mir` are
wrapped as a cross check: an item they lowered must be recorded. For
`iroha_core` it records the items `sumeragi_commit_route_ir.read_items`
lowers, the production counterparts of the method bodies
`sumeragi_input_ir` compiles in isolation, and the interface leaves whose
declarations it pins.

Listed sites (they depend on the profile):
  * `assert` terminators with an arithmetic overflow message (add, sub, mul,
    shl, shr, neg) in run-time items;
  * the expansion of `debug_assert!`/`debug_assert_eq!`/`debug_assert_ne!`,
    located from the item's source and matched to exactly one MIR panic chain;
  * the compiler's UB checks (misaligned or null pointer dereference, null
    reference), present only when `ub_checks` (default: debug assertions) are on;
  * `UbChecks`/`overflow_checks` intrinsic reads, if any appear;
  * calls to standard-library functions that inherit the caller's overflow-check
    setting (`#[rustc_inherit_overflow_checks]` in library/core of the pinned
    toolchain: operator impls, Sum/Product, count/position, Enumerate, Step).

Counted, not listed (identical in both profiles): bounds checks, division and
remainder checks, unwrap/expect calls and explicit panics, and overflow checks
inside `const`/`static` initialisers (always checked by rustc).

`--check` compares the table with formal/lean/sumeragi_profile_sites.json, checks
that every pinned site has a reviewed verdict whose Lean theorems exist, and
regenerates the release-path Lean programs. `--refresh` rewrites the pinned
table after review, keeping verdicts of unchanged sites. Without `--mir` the
reducer MIR is emitted with the gate's flags. The `node` section (iroha_core) is
checked only with `--core-mir FILE` or `--compile-core`.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from types import ModuleType, SimpleNamespace

from isi_catalog import ROOT
from rust_text import mask_rust_comments
import sumeragi_reducer_mir as reader
from sumeragi_reducer_mir import Unsupported

PIN = ROOT / "formal/lean/sumeragi_profile_sites.json"
LEAN = ROOT / "formal/lean/Sumeragi"
# Directories searched for free functions and constants, whose MIR names carry no path.
CRATES = {"iroha_sumeragi": ROOT / "crates/iroha_sumeragi/src", "iroha_core": ROOT / "crates/iroha_core/src/sumeragi"}

OVERFLOW = {
    "attempt to compute `{} + {}`, which would overflow": "add",
    "attempt to compute `{} - {}`, which would overflow": "sub",
    "attempt to compute `{} * {}`, which would overflow": "mul",
    "attempt to shift left by `{}`, which would overflow": "shl",
    "attempt to shift right by `{}`, which would overflow": "shr",
    "attempt to negate `{}`, which would overflow": "neg",
}
UB_CHECKS = {
    "misaligned pointer dereference: address must be a multiple of {} but is {}": "ub:align",
    "null pointer dereference occurred": "ub:null",
    "null reference produced": "ub:null-ref",
}
SAME_ASSERTS = {
    "index out of bounds: the length is {} but the index is {}": "bounds",
    "attempt to divide `{}` by zero": "division",
    "attempt to calculate the remainder of `{}` with a divisor of zero": "division",
    "attempt to compute `{} / {}`, which would overflow": "division",
    "attempt to compute the remainder of `{} % {}`, which would overflow": "division",
}
PANIC_CALLEES = re.compile(
    r"^(?:core::panicking::|std::rt::)?(?:panic|panic_fmt|panic_nounwind|panic_explicit|panic_display|"
    r"panic_str_2015|begin_panic|unreachable_display|assert_failed(?:::<.*>)?|panic_bounds_check|"
    r"core::option::unwrap_failed|core::option::expect_failed|core::result::unwrap_failed)$")
UNWRAP_CALLEES = re.compile(r"^std::(?:option::Option|result::Result)::<.*>::(?:unwrap|expect)$")
INTEGER = r"(?:u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize)"
# Library functions compiled with #[rustc_inherit_overflow_checks] in library/core of the
# pinned toolchain (ops/arith.rs, ops/bit.rs, iter/traits/{accum,iterator}.rs,
# iter/adapters/*.rs count/advance/enumerate, iter/range.rs Step, num/*_macros.rs).
INHERIT = [
    (re.compile(r"^<&?" + INTEGER + r" as (?:std::ops::)?(Add|Sub|Mul|Neg|Shl|Shr)(?:Assign)?(?:<[^>]*>)?>::\w+$"),
     "operator impl"),
    (re.compile(r"^<.* as Iterator>::(count|position|rposition|sum::<" + INTEGER + r">|product::<" + INTEGER + r">)$"),
     "iterator count/sum"),
    (re.compile(r"^<.* as Iterator>::enumerate$"), "Enumerate counter (constructed)"),
    (re.compile(r"^<(?:std::iter::)?Enumerate<.*> as (?:Iterator|DoubleEndedIterator)>::(next|nth|next_back|nth_back|"
                r"advance_by|advance_back_by|fold|rfold|try_fold|try_rfold|for_each|count|__iterator_get_unchecked)(?:::<.*>)?$"),
     "Enumerate counter"),
    (re.compile(r"^<(?:std::iter::)?(?:Filter|Flatten|FlatMap|Chain|Skip|Take|Peekable|Cycle)<.*> as Iterator>::(advance_by|nth)$"),
     "iterator advance"),
    (re.compile(r"^<std::ops::RangeFrom<" + INTEGER + r"> as Iterator>::\w+$"), "Step::forward"),
    (re.compile(r"^core::num::<impl " + INTEGER + r">::(pow|abs|next_power_of_two|next_multiple_of|div_exact)$"),
     "integer method"),
]
CHECK_INTRINSICS = re.compile(r"\b(?:UbChecks|ub_checks|overflow_checks|RuntimeChecks)\b")


@dataclass(frozen=True)
class Item:
    crate: str
    header: str
    text: str
    ctfe: bool = False
    readers: tuple[str, ...] = ()
    section: str = "reducer"        # reducer translators, or node translators ("node")

    @property
    def name(self) -> str:
        return normalize(self.header) + (" [CTFE]" if self.ctfe else "")


@dataclass
class Table:
    rows: list[dict] = field(default_factory=list)
    counts: dict[str, dict[str, int]] = field(default_factory=dict)
    items: dict[str, dict] = field(default_factory=dict)
    scans: list | None = None
    texts: dict[str, "Item"] = field(default_factory=dict)      # not pinned; for premise checks


def normalize(header: str) -> str:
    """Drop rustc's line:column spans so unrelated edits elsewhere in a file keep the name."""
    header = header.removesuffix(" {")
    return re.sub(r"(<impl at [^:>]+|\{closure@[^:}]+):\d+:\d+: \d+:\d+", r"\1", header)


# --------------------------------------------------------------------------- discovery


class _Recording(str):
    """A MIR string whose contiguous slices are `_Body` values that record a read when a
    translator inspects their text. `reads` holds (start, stop, translator, stack).

    Lines (`splitlines`) and `re` match groups taken from the whole text are `_Body` slices
    too. Any other inspection of the whole text (a search, a comparison, a copy) is recorded
    in `whole` as (translator, stack, operation)."""

    reads: set
    whole: set

    def __getitem__(self, key):
        if isinstance(key, slice):
            start, stop, step = key.indices(len(self))
            if step == 1:
                return _Body(str.__getitem__(self, key), self, start)
            self._note_whole("strided slice")
            return str.__getitem__(self, key)
        if isinstance(key, int) and -len(self) <= key < len(self):
            key %= len(self)
            return _Body(str.__getitem__(self, key), self, key)
        return str.__getitem__(self, key)

    def _note_whole(self, op):
        if _Recording.current is not None:
            self.whole.add((_Recording.current, _stack(), op))

    def splitlines(self, keepends=False):
        out, at = [], 0
        for line in str.splitlines(self, True):
            size = len(line) if keepends else len(str.splitlines(line)[0])
            out.append(self[at:at + size])
            at += len(line)
        return out

    def split(self, sep=None, maxsplit=-1):
        if not sep:
            self._note_whole("split on whitespace")
            return str.split(self, sep, maxsplit)
        out, at = [], 0
        while maxsplit < 0 or len(out) < maxsplit:
            found = str.find(self, sep, at)
            if found < 0:
                break
            out.append(self[at:found])
            at = found + len(sep)
        out.append(self[at:])
        return out

    __hash__ = str.__hash__


_Recording.current = None
_Recording.whole = set()


# Stack strings by the ids of the frames' code objects (hashing code objects is slow); each
# entry keeps its code objects alive, so an id cannot be reused while the entry exists.
_STACKS: dict[tuple, tuple[str, tuple]] = {}


def _stack() -> str:
    """The translator-module functions on the call stack, innermost first."""
    codes = []
    frame = sys._getframe(1)
    while frame is not None:
        codes.append(frame.f_code)
        frame = frame.f_back
    key = tuple(map(id, codes))
    if (known := _STACKS.get(key)) is None:
        known = _STACKS[key] = (_stack_names(sys._getframe(1)), tuple(codes))
    return known[0]


def _stack_names(frame) -> str:
    names = []
    while frame is not None:
        module = frame.f_globals.get("__name__", "")
        if module.startswith("sumeragi_") and module != __name__ and frame.f_globals is not globals():
            name = f"{module.removeprefix('sumeragi_')}.{frame.f_code.co_name}"
            if not names or names[-1] != name:
                names.append(name)
        frame = frame.f_back
    return " < ".join(names)


class _Body(str):
    """A slice of a `_Recording`. Taking it records nothing (index passes slice every body);
    inspecting its text (any str method or operator except `len`, hashing and identity, a
    `re` function or a pattern method) records the slice as read."""

    def __new__(cls, text, recording, start):
        self = str.__new__(cls, text)
        self._recording, self._start = recording, start
        return self

    def _note(self):
        self._recording.reads.add((self._start, self._start + len(self), _Recording.current, _stack()))

    def __getitem__(self, key):
        if isinstance(key, slice):
            start, stop, step = key.indices(len(self))
            if step == 1:
                return _Body(str.__getitem__(self, key), self._recording, self._start + start)
        self._note()
        return str.__getitem__(self, key)

    def __radd__(self, other):
        self._note()
        return other + str.__str__(self)

    __hash__ = str.__hash__


def _inspecting(name):
    method = getattr(str, name)

    def wrapper(self, *args, **kwargs):
        self._note()
        return method(self, *args, **kwargs)
    wrapper.__name__ = name
    return wrapper


_INSPECT = ("capitalize casefold center count encode endswith expandtabs find format format_map index "
            "isalnum isalpha isascii isdecimal isdigit isidentifier islower isnumeric isprintable isspace "
            "istitle isupper join ljust lower lstrip partition removeprefix removesuffix replace rfind rindex "
            "rjust rpartition rsplit rstrip split splitlines startswith strip swapcase title translate upper "
            "zfill __contains__ __iter__ __add__ __mul__ __rmul__ __mod__ __rmod__ __format__ __str__ __repr__ "
            "__eq__ __ne__ __lt__ __le__ __gt__ __ge__ __getnewargs__").split()
for _name in _INSPECT:
    if hasattr(str, _name):
        setattr(_Body, _name, _inspecting(_name))


def _whole(name):
    method = getattr(str, name)

    def wrapper(self, *args, **kwargs):
        self._note_whole(name)
        return method(self, *args, **kwargs)
    wrapper.__name__ = name
    return wrapper


for _name in _INSPECT:
    if hasattr(str, _name) and _name not in ("splitlines", "split"):
        setattr(_Recording, _name, _whole(_name))

# Inspections of the whole text that only locate or test (positions, matches whose groups are
# slices, booleans, counts). Any other (a copy, a substitution, a split the recorder does not
# map to slices) would hand a translator text the recorder cannot follow, and fails the run.
_WHOLE_SEARCHES = {"find", "rfind", "index", "rindex", "count", "startswith", "endswith", "__contains__",
                   "__eq__", "__ne__"} | {f"{kind}.{name}" for kind in ("re", "pattern")
                                         for name in ("match", "fullmatch", "search", "finditer", "findall")}

_RE_CALLS = ("match", "fullmatch", "search", "sub", "subn", "split", "findall", "finditer")


def _note_bodies(args, kwargs, op="re"):
    for value in (*args, *kwargs.values()):
        if isinstance(value, _Body):
            value._note()
        elif isinstance(value, _Recording):
            value._note_whole(op)


class _Match:
    """A match on the whole recording whose groups are `_Body` slices of it."""

    def __init__(self, match, recording):
        self._match, self._recording = match, recording

    def __getattr__(self, name):
        return getattr(self._match, name)

    def _piece(self, group):
        start, stop = self._match.span(group)
        return None if start < 0 else self._recording[start:stop]

    def group(self, *groups):
        if len(groups) <= 1:
            return self._piece(groups[0] if groups else 0)
        return tuple(self._piece(g) for g in groups)

    __getitem__ = _piece

    def groups(self, default=None):
        pieces = (self._piece(i) for i in range(1, self._match.re.groups + 1))
        return tuple(default if p is None else p for p in pieces)

    def groupdict(self, default=None):
        return {k: default if (p := self._piece(k)) is None else p for k in self._match.re.groupindex}


def _whole_result(name, result, args, kwargs, finditer):
    """Re-express a `re` result over the whole recording through `_Body` slices."""
    recording = next((v for v in (*args, *kwargs.values()) if isinstance(v, _Recording)), None)
    if recording is None:
        return result
    if name in ("match", "fullmatch", "search"):
        return None if result is None else _Match(result, recording)
    if name == "finditer":
        return (_Match(m, recording) for m in result)
    if name == "findall":
        out = []
        for m in finditer():
            found = _Match(m, recording)
            count = m.re.groups
            pieces = [found.group(i) for i in range(count + 1)] if count != 1 else [None, found.group(1)]
            pieces = ["" if p is None else p for p in pieces]
            out.append(pieces[0] if count == 0 else pieces[1] if count == 1 else tuple(pieces[1:]))
        return out
    return result


class _Pattern:
    """A compiled pattern whose matching methods record `_Body` arguments."""

    def __init__(self, pattern):
        self._pattern = pattern

    def __getattr__(self, name):
        value = getattr(self._pattern, name)
        if name not in _RE_CALLS:
            return value

        def call(*args, **kwargs):
            _note_bodies(args, kwargs, f"pattern.{name}")
            return _whole_result(name, value(*args, **kwargs), args, kwargs,
                                 lambda: self._pattern.finditer(*args, **kwargs))
        return call


def _patch_re(saved: list) -> None:
    """Record `_Body` arguments of the `re` functions, of compiled patterns held by translator
    modules and of patterns translators compile while they run."""
    def unwrap(value):
        return value._pattern if isinstance(value, _Pattern) else value

    finditer = re.finditer
    for name in _RE_CALLS:
        original = getattr(re, name)

        def call(pattern, *args, _original=original, _name=name, **kwargs):
            _note_bodies(args, kwargs, f"re.{_name}")
            return _whole_result(_name, _original(unwrap(pattern), *args, **kwargs), args, kwargs,
                                 lambda: finditer(unwrap(pattern), *args, **kwargs))
        saved.append((re, name, original))
        setattr(re, name, call)
    compile_ = re.compile

    def compile_call(pattern, *args, **kwargs):
        compiled = compile_(unwrap(pattern), *args, **kwargs)
        caller = sys._getframe(1).f_globals.get("__name__", "")
        return _Pattern(compiled) if caller.startswith("sumeragi_") and caller != __name__ else compiled
    saved.append((re, "compile", compile_))
    re.compile = compile_call
    pattern_type = re.Pattern
    for module in list(sys.modules.values()):
        if isinstance(module, ModuleType) and module.__name__.startswith("sumeragi_") and module.__name__ != __name__:
            for attr, value in list(vars(module).items()):
                if isinstance(value, pattern_type):
                    saved.append((module, attr, value))
                    setattr(module, attr, _Pattern(value))
    # `isinstance(p, re.Pattern)` (a translator choosing between a pattern and a literal) must
    # still hold for a proxy; `re`'s own `_compile` then returns the proxy, which delegates.
    saved.append((re, "Pattern", pattern_type))
    re.Pattern = (pattern_type, _Pattern)


def item_index(mir: str) -> list[tuple[int, int, str, bool]]:
    """Start, end, header and CTFE flag of every item with a body."""
    out = []
    for hit in re.finditer(r"^(?:fn |const |static )[^\n]*\{$", mir, re.M):
        end = mir.find("\n}\n", hit.end())
        if end < 0:
            raise Unsupported(f"unterminated MIR item {hit[0][:80]}")
        before = mir.rfind("\n\n", 0, hit.start())
        ctfe = mir[before:hit.start()].strip().startswith("// MIR FOR CTFE")
        out.append((hit.start(), end + 3, hit[0], ctfe))
    return out


# A call stack that inspects at least this share of the MIR's `fn` bodies is a text search
# over the whole crate (a completeness check such as "every statement naming the
# certificate cache"), not a lowering of those bodies. Its reads are not attributed; the
# set of such stacks is pinned (`scans` in the JSON) and `--check` fails when it changes.
SCAN_SHARE = 0.9


def _classify(reads, index, size=None) -> tuple[dict[int, set[str]], set[str], dict[str, int]]:
    """Item start -> translators that inspected it; whole-crate scan stacks; counts of the
    reads that name no single body (`prefix`: a span over several items; `header`: a span
    inside one item's header line, which is the signature and the same in both profiles)."""
    import bisect

    starts = [start for start, *_ in index]
    per_stack: dict[tuple[str, str], set[int]] = {}
    skipped = {"prefix": 0, "header": 0}
    for start, stop, who, stack in reads:
        if who is None:
            continue
        i = max(bisect.bisect_right(starts, start) - 1, 0)
        cover = []
        while i < len(index) and index[i][0] < stop:
            if index[i][1] > start:
                cover.append(i)
            i += 1
        if len(cover) > 1:
            # A whole-file prefix or suffix (`mir[:pos].rfind(...)`) locates; a span over several
            # items anywhere else would be a read of those bodies that names none of them.
            if size is not None and start != 0 and stop != size:
                raise Unsupported(f"a read spans {len(cover)} items and is not a prefix or suffix: "
                                  f"{who}: {stack} at {start}..{stop}")
            skipped["prefix"] += 1
            continue
        if cover and stop <= index[cover[0]][0] + len(index[cover[0]][2]):
            skipped["header"] += 1
            continue
        per_stack.setdefault((who, stack), set()).update(index[c][0] for c in cover)
    functions = sum(1 for _, _, header, _ in index if header.startswith("fn "))
    scans = {f"{who.removeprefix('sumeragi_')}: {stack}" for (who, stack), items in per_stack.items()
             if len(items) >= SCAN_SHARE * functions}
    out: dict[int, set[str]] = {}
    for (who, stack), items in per_stack.items():
        if f"{who.removeprefix('sumeragi_')}: {stack}" in scans:
            continue
        for item_start in items:
            out.setdefault(item_start, set()).add(who.removeprefix("sumeragi_"))
    return out, scans, skipped


def _clear_caches() -> None:
    """Empty every memoized function of the loaded `sumeragi_*` modules."""
    for module in list(sys.modules.values()):
        if isinstance(module, ModuleType) and module.__name__.startswith("sumeragi_"):
            for attr in list(vars(module).values()):
                if callable(getattr(attr, "cache_clear", None)):
                    attr.cache_clear()


def _is_translator(value) -> bool:
    return callable(getattr(value, "generate", None)) and isinstance(getattr(value, "OUTPUT", None), Path)


def _translators(gate: ModuleType) -> list[tuple[str, object]]:
    """(label, translator) for every translator the reducer gate imports: each imported
    module with `OUTPUT` and `generate`, and each `SimpleNamespace` with both that such a
    module exposes (a second program of the same translator, e.g. `verifier.tc`)."""
    out = []
    for module in vars(gate).values():
        if not isinstance(module, ModuleType) or not _is_translator(module):
            continue
        out.append((module.__name__, module))
        out += [(f"{module.__name__}.{attr}", value) for attr, value in vars(module).items()
                if isinstance(value, SimpleNamespace) and _is_translator(value)]
    return out


# Translators whose run calls other registered translators (outer -> reused), from the last
# `reducer_reads`; the reused translators' reads during that call are the outer's.
REUSED: dict[str, list[str]] = {}
# (translator, stack, operation) of every inspection of the whole MIR text in the last run.
WHOLE: set = set()


def reducer_reads(mir: str) -> dict[int, set[str]]:
    """Run every registered reducer translator on a recording MIR; map item start -> translators."""
    import bisect
    import sumeragi_reducer_refinement as gate

    index = item_index(mir)
    starts = [start for start, *_ in index]
    recording = _Recording(mir)
    recording.reads = set()
    recording.whole = set()
    translators = _translators(gate)
    called: dict[str, int] = {}
    reused: dict[str, set[str]] = {}
    seen_texts: list[tuple[str, str]] = []
    saved = []

    def label(name, translator):
        original = translator.generate

        def wrapped(text, *args, **kwargs):
            if _Recording.current is not None:
                # A translator that reuses another's checks: the bodies those checks read are
                # read by the outer translator, so they stay attributed to it.
                reused.setdefault(_Recording.current, set()).add(name)
                return original(text, *args, **kwargs)
            # Translators share memoized helpers; start each one cold so that every body it
            # uses is inspected, and attributed to it, rather than served from another's cache.
            _clear_caches()
            who, _Recording.current = _Recording.current, name
            called[name] = called.get(name, 0) + 1
            try:
                return original(text, *args, **kwargs)
            finally:
                _Recording.current = who
        return original, wrapped

    def spy(kind, original):
        def wrapped(*args, **kwargs):
            result = original(*args, **kwargs)
            text = result if kind == "method" else args[0]
            seen_texts.append((kind, text))
            return result
        return wrapped

    spies = {name: spy(name, getattr(reader, name)) for name in ("method", "blocks")}
    try:
        for name, translator in translators:
            original, wrapped = label(name, translator)
            saved.append((translator, "generate", original))
            translator.generate = wrapped
        _patch_re(saved)
        targets = []
        for module in list(sys.modules.values()):
            if not isinstance(module, ModuleType) or not module.__name__.startswith("sumeragi_"):
                continue
            for name in spies:
                if getattr(module, name, None) is getattr(reader, name):
                    targets.append((module, name, getattr(module, name)))
            for attr in vars(module).values():
                if callable(getattr(attr, "cache_clear", None)):
                    attr.cache_clear()
        saved += targets
        for module, name, _ in targets:
            setattr(module, name, spies[name])
        produced = gate.programs(recording)
    finally:
        for module, name, original in reversed(saved):
            setattr(module, name, original)
        _clear_caches()
    names = [name for name, _ in translators]
    outputs = {t.OUTPUT for _, t in translators}
    if sorted(called) != sorted(names) or set(called.values()) != {1} \
            or len(outputs) != len(translators) or set(produced) != outputs:
        missing = sorted(p.name for p in set(produced) - outputs)
        raise Unsupported(f"translator registry changed: called {called}, found {len(translators)} "
                          f"translators, produced {len(produced)} programs, unlabelled outputs {missing}")
    REUSED.clear()
    REUSED.update({outer: sorted(inner) for outer, inner in reused.items()})
    WHOLE.clear()
    WHOLE.update((who, stack, op) for who, stack, op in recording.whole)
    copies = sorted({f"{who.removeprefix('sumeragi_')}: {stack} [{op}]" for who, stack, op in recording.whole if op not in _WHOLE_SEARCHES})
    if copies:
        raise Unsupported(f"whole-text inspections the recorder cannot follow: {copies}")
    blind = sorted(set(names) - {who for _, _, who, _ in recording.reads})
    if blind:
        raise Unsupported(f"translators that inspected no MIR text the recorder saw: {blind}")
    reads, scans, _ = _classify(set(recording.reads), index, len(mir))
    ops: dict[str, set[str]] = {}
    for who, _, op in recording.whole:
        ops.setdefault(who.removeprefix("sumeragi_"), set()).add(op)
    # A search of the whole text (`x in mir`, `mir.find`, a `re` call on it) locates or tests;
    # what it yields is attributed when inspected (lines, characters and match groups are
    # slices). Each translator's kinds of whole-text search are pinned with the scans.
    scans |= {f"{who} [whole text: {', '.join(sorted(o))}]" for who, o in ops.items()}
    headers = {index[bisect.bisect_left(starts, s)][2].removesuffix(" {") for s in reads}
    for kind, text in seen_texts:
        first = str.split(text, "\n", 1)[0].removesuffix(" {")
        if first.startswith(("fn ", "const ", "static ")) and first not in headers:
            raise Unsupported(f"{kind} lowered an item the recorder did not see: {first[:100]}")
    reads[-2] = scans
    return reads


class _Stop(Exception):
    pass


def input_ir_declarations() -> list[tuple[str, str | None, str, str]]:
    """Return (path, owner, declaration, role) of each function sumeragi_input_ir reads or pins."""
    import sumeragi_input_ir as inp

    found = []
    saved = {name: getattr(inp, name) for name in ("read_body", "_declaration", "compile_mir")}

    def body(text, code, declaration, owner, path):
        found.append((path, owner, declaration, "input_ir body"))
        return saved["read_body"](text, code, declaration, owner, path)

    def declaration(code, decl, owner, path):
        found.append((path, owner, decl, "input_ir interface"))
        return saved["_declaration"](code, decl, owner, path)

    def stop(*_):
        raise _Stop

    inp.read_body, inp._declaration, inp.compile_mir = body, declaration, stop
    try:
        inp.generate()
    except _Stop:
        pass
    else:
        raise Unsupported("sumeragi_input_ir.generate returned without compiling")
    finally:
        for name, value in saved.items():
            setattr(inp, name, value)
    out = []
    for path, owner, decl, role in found:
        fn = re.search(r"\bfn\s+(\w+)\s*\(", decl)
        if fn:
            path = str(Path(path).resolve().relative_to(ROOT)) if Path(path).is_absolute() else path
            out.append((path, owner, decl, role))
    if not any(role == "input_ir body" for *_, role in out):
        raise Unsupported("sumeragi_input_ir read no method body")
    return out


# Unlike impl methods, free functions have no source coordinates in their MIR
# headings. Pin both the input reader's source path and the complete emitted
# signature, including the borrowed event for the private refusal predicate.
_CUSTODY_PATH = "crates/iroha_core/src/sumeragi/driver/custody.rs"
_CUSTODY_ARGS = ("_1: &mut BodyLedger, _2: &iroha_sumeragi::Core, "
                 "_3: &dyn iroha_sumeragi::crypto::Crypto, _4: u64, _5: ")
_CUSTODY_HEADERS = {
    "admit": f"fn driver::custody::admit({_CUSTODY_ARGS}iroha_sumeragi::api::Event) "
             "-> std::option::Option<iroha_sumeragi::api::Event>",
    "refuses": f"fn refuses({_CUSTODY_ARGS}&iroha_sumeragi::api::Event) -> bool",
}


def _fn_pattern(path: str, owner: str | None, decl: str) -> re.Pattern:
    name = re.search(r"\bfn\s+(\w+)\s*\(", decl)[1]
    if owner is None:
        if path != _CUSTODY_PATH or name not in _CUSTODY_HEADERS:
            raise Unsupported(f"unreviewed input_ir free function {path}::{name}")
        first = re.search(r"\(\s*\w+\s*:\s*(&(?:mut )?)(\w+)\s*,", decl)
        if not first or first.groups() != ("&mut ", "BodyLedger"):
            raise Unsupported(f"unsupported input_ir free function declaration: {decl}")
        return re.compile("^" + re.escape(_CUSTODY_HEADERS[name] + " {") + "$")
    return re.compile(r"^fn [\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::" + re.escape(name)
                      + r"\(_1: &(?:mut )?(?:[\w:]+::)?" + re.escape(owner) + r"\b[^\n]*\{$")


def core_items(core_mir: Path, reducer_mir: str) -> list[Item]:
    """Items of iroha_core (and reducer interface leaves) that the node translators read."""
    import sumeragi_commit_route_ir as route

    lowered: dict[str, str] = {}
    original = route.blocks

    def spy(text):
        lowered[text.split("\n", 1)[0].removesuffix(" {")] = text
        return original(text)

    route.blocks = spy
    try:
        route.read_items(core_mir)
    finally:
        route.blocks = original
    items = [Item("iroha_core", header, text + ("\n" if not text.endswith("\n") else ""), False,
                  ("commit_route_ir",), "node") for header, text in lowered.items()]
    wanted = {}
    reducer: dict[str, tuple[str, set[str]]] = {}
    for path, owner, decl, role in input_ir_declarations():
        pattern = _fn_pattern(path, owner, decl)
        if path.startswith("crates/iroha_core/"):
            wanted.setdefault(pattern, set()).add(role)
        elif path.startswith("crates/iroha_sumeragi/"):
            hits = list(re.compile(pattern.pattern, re.M).finditer(reducer_mir))
            if len(hits) != 1:
                raise Unsupported(f"expected one reducer item {path}::{decl}")
            end = reducer_mir.find("\n}\n", hits[0].end())
            header = hits[0][0].removesuffix(" {")
            # input_ir pins each interface once per selected method: one item, merged roles.
            reducer.setdefault(header, (reducer_mir[hits[0].start():end + 3], set()))[1].add(role)
        else:
            raise Unsupported(f"unexpected input_ir path {path}")
    found: dict[re.Pattern, list[str]] = {p: [] for p in wanted}
    with core_mir.open(encoding="utf-8") as lines:
        for line in lines:
            if not line.startswith("fn "):
                continue
            hits = [p for p in wanted if p.match(line.rstrip("\n"))]
            if not hits:
                continue
            body = [line]
            for more in lines:
                body.append(more)
                if more == "}\n":
                    break
            for p in hits:
                found[p].append("".join(body))
    for pattern, texts in found.items():
        if len(texts) != 1:
            raise Unsupported(f"expected one iroha_core item for {pattern.pattern}")
        header = texts[0].split("\n", 1)[0].removesuffix(" {")
        if header in lowered:
            continue
        items.append(Item("iroha_core", header, texts[0], False, tuple(sorted(wanted[pattern])), "node"))
    return items + [Item("iroha_sumeragi", header, text, False, tuple(sorted(roles)), "node")
                    for header, (text, roles) in reducer.items()]


# --------------------------------------------------------------------------- MIR structure


@dataclass
class Body:
    locals: dict[str, str]
    blocks: dict[str, list[str]]          # every block, cleanup included
    cleanup: set[str]
    defs: dict[str, list[str]]


def parse(item: Item) -> Body:
    lines = item.text.rstrip("\n").split("\n")
    if lines[-1] != "}":
        raise Unsupported(f"unterminated MIR body {item.name}")
    locals_ = {}
    if lines[0].startswith("fn "):
        opening = lines[0].index("(")
        depth = 0
        for k in range(opening, len(lines[0])):
            depth += {"(": 1, ")": -1}.get(lines[0][k], 0)
            if depth == 0:
                break
        for param in split_args(lines[0][opening + 1:k]):
            name, _, typ = param.partition(": ")
            if not re.fullmatch(r"_\d+", name):
                raise Unsupported(f"unrecognized MIR parameter {param} in {item.name}")
            locals_[name] = typ
    blocks: dict[str, list[str]] = {}
    cleanup: set[str] = set()
    i = 1
    while i < len(lines) - 1:
        line = lines[i]
        header = re.fullmatch(r"    (bb\d+)( \(cleanup\))?: \{", line)
        if header:
            name = header[1]
            if name in blocks:
                raise Unsupported(f"duplicate block {name} in {item.name}")
            body = []
            i += 1
            while i < len(lines) - 1 and lines[i] != "    }":
                if not re.fullmatch(r"        \S.*;", lines[i]):
                    raise Unsupported(f"unexpected MIR instruction in {item.name}: {lines[i]}")
                body.append(lines[i].strip())
                i += 1
            if not body:
                raise Unsupported(f"empty block {name} in {item.name}")
            blocks[name] = body
            if header[2]:
                cleanup.add(name)
        elif m := re.fullmatch(r"\s+let (?:mut )?(_\d+): (.+);", line):
            locals_[m[1]] = m[2]
        i += 1
    if "bb0" not in blocks:
        raise Unsupported(f"missing entry block in {item.name}")
    defs: dict[str, list[str]] = {}
    for body in blocks.values():
        for statement in body[:-1]:
            if m := re.fullmatch(r"(_\d+) = (.+);", statement):
                defs.setdefault(m[1], []).append(m[2])
        if m := re.fullmatch(r"(_\d+) = (.+);", body[-1]):
            defs.setdefault(m[1], []).append(m[2])
    return Body(locals_, blocks, cleanup, defs)


def split_call(terminator: str) -> tuple[str | None, str, list[str], str]:
    """Destination, callee, arguments and edge text of a call terminator."""
    arrow = terminator.rfind(") -> ")
    if arrow < 0:
        raise Unsupported(f"unrecognized MIR terminator: {terminator}")
    depth = 0
    for k in range(arrow, -1, -1):
        depth += {")": 1, "(": -1}.get(terminator[k], 0)
        if depth == 0:
            break
    else:
        raise Unsupported(f"unbalanced MIR call: {terminator}")
    head, args, edges = terminator[:k], terminator[k + 1:arrow], terminator[arrow + 5:].removesuffix(";")
    dest = None
    if m := re.match(r"(_\d+) = ", head):
        dest, head = m[1], head[m.end():]
    elif head.startswith("("):
        depth = 0
        for j, ch in enumerate(head):
            depth += {"(": 1, ")": -1}.get(ch, 0)
            if depth == 0:
                break
        if not head[j + 1:].startswith(" = "):
            raise Unsupported(f"unrecognized MIR call destination: {terminator}")
        dest, head = head[:j + 1], head[j + 4:]
    return dest, head, split_args(args), edges


def split_args(text: str, angle: bool = True) -> list[str]:
    """Split at top-level commas. MIR types nest <>; Rust source compares with < and >."""
    out, depth, start = [], 0, 0
    opening, closing = ("([{<", ")]}>") if angle else ("([{", ")]}")
    for k, ch in enumerate(text):
        if ch in opening:
            depth += 1
        elif ch in closing and not (ch == ">" and text[k - 1] == "-"):
            depth -= 1
        elif ch == "," and depth == 0:
            out.append(text[start:k].strip())
            start = k + 1
    if text.strip():
        out.append(text[start:].strip())
    return out


def terminator_kind(term: str) -> str:
    if term in ("return;", "resume;", "unreachable;") or term.startswith("terminate"):
        return "exit"
    if term.startswith("goto -> "):
        return "goto"
    if term.startswith("switchInt("):
        return "switch"
    if term.startswith("assert("):
        return "assert"
    if term.startswith("drop("):
        return "drop"
    if ") -> " in term:
        return "call"
    raise Unsupported(f"unrecognized MIR terminator: {term}")


def successors(term: str) -> list[str]:
    """Normal successors only; unwind and cleanup targets are excluded."""
    kind = terminator_kind(term)
    if kind == "exit":
        return []
    if kind == "goto":
        return [term.removeprefix("goto -> ").removesuffix(";")]
    if kind == "switch":
        return re.findall(r"(?:\d+|otherwise): (bb\d+)", term.split(" -> [", 1)[1])
    edges = term.rsplit(") -> ", 1)[1]
    if m := re.match(r"\[(?:success|return): (bb\d+)", edges):
        return [m[1]]
    return []           # a diverging call: its only edge is an unwind target


def assert_parts(term: str) -> tuple[str, str, list[str], str]:
    m = re.fullmatch(r'assert\((.+?), "((?:[^"\\]|\\.)*)"(.*)\) -> \[success: (bb\d+), unwind[^\]]*\];', term)
    if not m:
        raise Unsupported(f"unrecognized MIR assert: {term}")
    return m[1], m[2], split_args(m[3].removeprefix(", ")), m[4]


def operand_type(operand: str, body: Body) -> str | None:
    operand = operand.strip()
    if m := re.fullmatch(r"const (?:-?\d+)_(\w+)", operand):
        return m[1]
    if operand in ("const true", "const false"):
        return "bool"
    if m := re.fullmatch(r"(?:move|copy) (.+)", operand):
        place = m[1]
        if re.fullmatch(r"_\d+", place):
            return body.locals.get(place)
        if t := re.search(r": ([^:()][^()]*)\)$", place):
            return t[1].strip()
    return None


def binary_types(local: str, body: Body) -> list[str | None]:
    for definition in body.defs.get(local, []):
        if m := re.fullmatch(r"\w+\((.*)\)", definition):
            return [operand_type(x, body) for x in split_args(m[1])]
    return []


# --------------------------------------------------------------------------- source spans


class Sources:
    def __init__(self):
        self.cache: dict[str, tuple[str, str, list[int]]] = {}
        self.closures: dict[str, list[tuple[int, int, int, int]]] = {}

    def load(self, path: str):
        if path not in self.cache:
            text = (ROOT / path).read_text(encoding="utf-8")
            starts = [0] + [m.end() for m in re.finditer("\n", text)]
            self.cache[path] = (text, mask_rust_comments(text), starts)
        return self.cache[path]

    def offset(self, path: str, line: int, col: int = 1) -> int:
        return self.load(path)[2][line - 1] + col - 1

    def line_of(self, path: str, offset: int) -> int:
        import bisect
        return bisect.bisect_right(self.load(path)[2], offset)

    def note_closures(self, mir: str):
        for m in re.finditer(r"\{closure@([^:}]+):(\d+):(\d+): (\d+):(\d+)\}", mir):
            spans = self.closures.setdefault(m[1], [])
            span = tuple(int(x) for x in m.groups()[1:])
            if span not in spans:
                spans.append(span)

    def span(self, item: Item) -> tuple[str, int, int] | None:
        """Source path and offsets of the item's own body (for a method a `macro_rules!`
        generates, that macro's definition), or None for derive output and free
        functions without a unique definition."""
        header = item.header
        if item.crate == "iroha_core" and header in _CUSTODY_HEADERS.values():
            name, = (n for n, h in _CUSTODY_HEADERS.items() if h == header)
            masked = self.load(_CUSTODY_PATH)[1]
            hits = list(re.finditer(r"(?m)^(?:pub )?(fn " + name + r")\(", masked))
            if len(hits) != 1:
                raise Unsupported(f"expected one free function {_CUSTODY_PATH}::{name}")
            start = hits[0].start(1)
            return _CUSTODY_PATH, start, _match(masked, masked.index("{", start)) + 1
        if m := re.match(r"^fn [^(]*::\{closure#\d+\}\(_1: (?:&mut |&)?\{closure@([^:}]+):(\d+):(\d+): (\d+):(\d+)\}", header):
            path = m[1]
            return path, self.offset(path, int(m[2]), int(m[3])), self.offset(path, int(m[4]), int(m[5]))
        if m := re.match(r"^fn [\w:]*<impl at ([^:>]+):(\d+):(\d+): (\d+):(\d+)>::(\w+)\(", header):
            path, name = m[1], m[6]
            text, masked, _ = self.load(path)
            begin = self.offset(path, int(m[2]), int(m[3]))
            stop = self.offset(path, int(m[4]), int(m[5]))
            if not masked[begin:stop].lstrip().startswith(("impl", "unsafe impl")):
                return None                     # derive or other macro expansion
            opening = masked.find("{", stop)
            close = _match(masked, opening)
            fns = [f for f in re.finditer(r"\bfn\s+" + re.escape(name) + r"\b", masked[opening:close])
                   if _depth(masked, opening, opening + f.start()) == 1]
            if not fns:
                return self.macro_body(item, path, opening, close, name)
            if len(fns) != 1:
                raise Unsupported(f"{path}: expected one fn {name} in the impl at line {m[2]}")
            start = opening + fns[0].start()
            body = masked.find("{", start)
            return path, start, _match(masked, body) + 1
        if m := re.match(r"^(fn|const|static) (\w+)[(:]", header):
            pattern = re.compile(r"\b" + m[1] + r"\s+" + re.escape(m[2]) + r"\b\s*[(<:]")
            crate = CRATES[item.crate]
            hits = []
            for path in sorted(crate.rglob("*.rs")):
                rel = str(path.relative_to(ROOT))
                if "/tests" in rel or rel.endswith("_tests.rs") or "/sim/" in rel:
                    continue
                masked = self.load(rel)[1]
                hits += [(rel, h.start()) for h in pattern.finditer(masked)]
            if len(hits) != 1:
                return None
            rel, start = hits[0]
            masked = self.load(rel)[1]
            brace = masked.find("{", start)
            semi = masked.find(";", start)
            if m[1] != "fn" and (semi >= 0 and (brace < 0 or semi < brace)):
                return rel, start, semi + 1
            return rel, start, _match(masked, brace) + 1
        return None

    def macro_body(self, item: Item, path: str, opening: int, close: int, name: str) -> tuple[str, int, int]:
        """The `macro_rules!` body that generates method `name` inside an impl block.

        The method must be named in exactly one macro invocation directly in the
        impl, and the macro must be defined exactly once in the item's crate; the
        whole definition is then scanned for profile-dependent source."""
        masked = self.load(path)[1]
        calls = []
        for call in re.finditer(r"\b(\w+)\s*!\s*[{(\[]", masked[opening:close]):
            start = opening + call.end() - 1
            if _depth(masked, opening, opening + call.start()) != 1:
                continue
            end = _match_any(masked, start)
            if re.search(r"\b" + re.escape(name) + r"\b", masked[start:end]):
                calls.append(call[1])
        if len(calls) != 1:
            raise Unsupported(f"{path}: expected fn {name}, or one macro invocation naming it, in its impl")
        pattern = re.compile(r"\bmacro_rules!\s*" + re.escape(calls[0]) + r"\s*\{")
        hits = []
        for file in sorted(CRATES[item.crate].rglob("*.rs")):
            rel = str(file.relative_to(ROOT))
            hits += [(rel, h) for h in pattern.finditer(self.load(rel)[1])]
        if len(hits) != 1:
            raise Unsupported(f"{path}: expected one macro_rules! {calls[0]} generating fn {name}")
        rel, hit = hits[0]
        definition = self.load(rel)[1]
        return rel, hit.start(), _match(definition, hit.end() - 1) + 1

    def own_text(self, path: str, start: int, stop: int) -> list[tuple[int, int]]:
        """Offset ranges of [start, stop) outside closures nested strictly inside it."""
        holes = []
        for span in self.closures.get(path, []):
            a, b = self.offset(path, span[0], span[1]), self.offset(path, span[2], span[3])
            if start < a and b <= stop and (a, b) != (start, stop):
                holes.append((a, b))
        holes.sort()
        out, at = [], start
        for a, b in holes:
            if a >= at:
                out.append((at, a))
                at = b
            else:
                at = max(at, b)
        out.append((at, stop))
        return out


def _match_any(masked: str, opening: int) -> int:
    """Offset just past the bracket matching the `{`, `(` or `[` at `opening`."""
    pairs = {"{": "}", "(": ")", "[": "]"}
    close, depth = pairs[masked[opening]], 0
    for k in range(opening, len(masked)):
        if masked[k] == masked[opening]:
            depth += 1
        elif masked[k] == close:
            depth -= 1
            if depth == 0:
                return k + 1
    raise Unsupported("unbalanced macro invocation")


def _match(masked: str, opening: int) -> int:
    if opening < 0 or masked[opening] != "{":
        raise Unsupported("missing Rust body")
    depth = 0
    for k in range(opening, len(masked)):
        if masked[k] == "{":
            depth += 1
        elif masked[k] == "}":
            depth -= 1
            if depth == 0:
                return k
    raise Unsupported("unbalanced Rust body")


def _depth(masked: str, opening: int, at: int) -> int:
    return masked.count("{", opening, at) - masked.count("}", opening, at)


OPERATOR_TOKENS = {
    "add": r"(?<![+=!<>])\+=?(?!=)",
    "sub": r"(?<![-=!<>])-(?![>-])=?",
    "mul": r"(?<=[\w)\]]\s)\*=?|(?<=[\w)\]])\*(?=\s)",
    "shl": r"(?<![<])<<=?(?![<])",
    "shr": r"(?<=[\w)\]]\s)>>=?|(?<=[\w)\]])>>(?=\s)",
    "neg": r"(?<![\w)\]\s])\s*-(?=[\w(])",
}


def locate(sources: Sources, span, op: str, ordinal: int, count: int, constants: list[str]) -> str:
    """Source line of the ordinal-th site of `op`, by operator tokens in source order."""
    if span is None:
        return "?"
    path, start, stop = span
    masked = sources.load(path)[1]
    hits = []
    for a, b in sources.own_text(path, start, stop):
        hits += [a + h.start() for h in re.finditer(OPERATOR_TOKENS[op], masked[a:b])]
    lines = [sources.line_of(path, h) for h in hits]
    if len(hits) == count:
        return f"{path}:{lines[ordinal]}"
    literal = [ln for ln in sorted(set(lines))
               if all(re.search(r"\b" + c + r"\b", masked[sources.offset(path, ln):sources.offset(path, ln + 1)])
                      for c in constants)]
    if constants and len(literal) == 1:
        return f"{path}:{literal[0]}"
    first, last = sources.line_of(path, start), sources.line_of(path, stop)
    return f"{path}:{first}-{last}"


# --------------------------------------------------------------------------- sites

DEBUG_MACRO = re.compile(r"\bdebug_assert(_eq|_ne)?!\s*\(")
DEBUG_CFG = re.compile(r"\bcfg!?\s*\(\s*(?:not\s*\(\s*)?(?:debug_assertions|overflow_checks|ub_checks)\b")


def predecessors(body: Body) -> dict[str, set[str]]:
    preds: dict[str, set[str]] = {}
    for name, stmts in body.blocks.items():
        if name in body.cleanup:
            continue
        for succ in successors(stmts[-1]):
            preds.setdefault(succ, set()).add(name)
    return preds


def panic_chains(body: Body) -> list[dict]:
    """Normal blocks ending in a panic call, walked back to the deciding switch."""
    preds = predecessors(body)
    out = []
    for name, stmts in body.blocks.items():
        if name in body.cleanup or terminator_kind(stmts[-1]) != "call":
            continue
        _, callee, args, _ = split_call(stmts[-1])
        if not PANIC_CALLEES.match(callee):
            continue
        chain, at = [name], name
        while True:
            back = preds.get(at, set())
            if len(back) != 1:
                decision = None
                break
            at = next(iter(back))
            if terminator_kind(body.blocks[at][-1]) == "switch":
                decision = at
                break
            chain.append(at)
        consts = " ".join(s for b in chain for s in body.blocks[b])
        out.append({"panic": name, "callee": callee, "args": args, "chain": sorted(chain, key=_bb),
                    "decision": decision, "constants": consts, "first": chain[-1]})
    return out


def _bb(name: str) -> int:
    return int(name[2:])


def debug_sites(item: Item, body: Body, sources: Sources, span) -> list[dict]:
    if span is None:
        return []
    path, start, stop = span
    text, masked, _ = sources.load(path)
    macros = []
    for a, b in sources.own_text(path, start, stop):
        segment = masked[a:b]
        if m := DEBUG_CFG.search(segment):
            raise Unsupported(f"{path}:{sources.line_of(path, a + m.start())}: cfg on the build profile "
                              f"inside {item.name}; its MIR blocks cannot be located")
        for m in DEBUG_MACRO.finditer(segment):
            opening = a + m.end() - 1
            depth, k = 0, opening
            for k in range(opening, len(masked)):
                depth += {"(": 1, ")": -1}.get(masked[k], 0)
                if depth == 0:
                    break
            macros.append((m[1] or "", a + m.start(), text[opening + 1:k]))
    if not macros:
        return []
    chains = panic_chains(body)
    used: set[str] = set()
    rows = []
    for kind, offset, args in macros:
        line = sources.line_of(path, offset)
        parts = split_args(args, angle=False)
        if kind:
            candidates = [c for c in chains if c["callee"].startswith(("core::panicking::assert_failed", "assert_failed"))
                          and f"AssertKind::{'Eq' if kind == '_eq' else 'Ne'}" in c["constants"]]
        elif len(parts) > 1:
            literal = re.match(r'\s*"((?:[^"\\]|\\.)*)"', parts[1])
            piece = re.split(r"\{", literal[1])[0] if literal else ""
            if not piece:
                raise Unsupported(f"{path}:{line}: debug_assert message has no leading literal")
            candidates = [c for c in chains if c["callee"].endswith("panic_fmt") and piece in c["constants"]]
        else:
            wanted = "assertionfailed:" + "".join(parts[0].split())     # whitespace-free, as compared
            candidates = [c for c in chains if c["callee"].endswith("panic")
                          and any("".join(a.split()).replace('const"', "").rstrip('"') == wanted for a in c["args"])]
        candidates = [c for c in candidates if c["panic"] not in used]
        if len(candidates) != 1 or candidates[0]["decision"] is None:
            raise Unsupported(f"{path}:{line}: expected one MIR panic chain for debug_assert{kind}! in {item.name}")
        chain = candidates[0]
        used.add(chain["panic"])
        switch = body.blocks[chain["decision"]][-1]
        cond = re.match(r"switchInt\((?:move|copy) (_\d+)\)", switch)
        types = binary_types(cond[1], body) if cond else []
        arms = dict(re.findall(r"(\d+|otherwise): (bb\d+)", switch))
        success = [b for b in arms.values() if b != chain["first"]]
        if len(set(success)) != 1:
            raise Unsupported(f"{path}:{line}: debug_assert decision has no unique success edge")
        rows.append({"block": chain["decision"], "line": f"{path}:{line}", "op": f"debug_assert{kind}",
                     "types": types, "detail": f"panic {chain['chain'][0]}..{chain['panic']}",
                     "success": success[0], "chain": chain["chain"]})
    return rows


def pointer_roots(local: str, body: Body, seen=None) -> set[str]:
    seen = seen or set()
    if local in seen:
        return set()
    seen.add(local)
    roots = set()
    for definition in body.defs.get(local, []):
        if "(BoxDerefTransmute)" in definition:
            roots.add("box")
        elif definition.startswith(("&raw const ", "&raw mut ")):
            roots.add("raw-borrow")
        elif definition.startswith(("&", "&mut ")):
            roots.add("reference")
        else:
            inner = re.findall(r"\b(_\d+)\b", definition)
            if not inner:
                roots.add("other")
            for x in inner:
                roots |= pointer_roots(x, body, seen) or {"other"}
    return roots


def ub_provenance(cond: str, args: list[str], body: Body) -> str:
    locals_ = re.findall(r"\b(_\d+)\b", cond + " " + " ".join(args))
    roots = set()
    for local in locals_:
        roots |= pointer_roots(local, body)
    if roots - {"other"}:
        roots.discard("other")
    return "+".join(sorted(roots)) or "other"


def inherit_kind(callee: str) -> str | None:
    for pattern, kind in INHERIT:
        if pattern.match(callee):
            return kind
    return None


def item_sites(item: Item, sources: Sources) -> tuple[list[dict], dict[str, int]]:
    body = parse(item)
    counts = {"bounds": 0, "division": 0, "unwrap": 0, "panic": 0, "const-eval overflow": 0}
    rows: list[dict] = []
    constant = item.header.startswith(("const ", "static ")) or item.ctfe
    span = None if constant else sources.span(item)
    if span is None and not constant:
        # No source body (derive or other proc-macro output, or an ambiguous free
        # function). A debug_assert! always decides on its boolean condition, so a
        # panic is accepted only when it is decided by an enum discriminant (a match).
        for chain in panic_chains(body):
            switch = body.blocks[chain["decision"]][-1] if chain["decision"] else ""
            cond = re.match(r"switchInt\((?:move|copy) (_\d+)\)", switch)
            if not cond or not any(d.startswith("discriminant(") for d in body.defs.get(cond[1], [])):
                raise Unsupported(f"no source body for {item.name}; its panic in {chain['panic']} "
                                  "is not decided by a match, so it could be a debug_assert!")
    debug = debug_sites(item, body, sources, span) if not constant else []
    debug_panics = {r["chain"][-1] for r in debug} | {b for r in debug for b in r["chain"]}
    overflow: list[tuple[str, str, list, list]] = []
    for name in sorted(body.blocks, key=_bb):
        stmts = body.blocks[name]
        for statement in stmts:
            if CHECK_INTRINSICS.search(statement.split(" = ", 1)[-1].split("(")[0]):
                rows.append({"block": name, "line": "?", "op": "intrinsic", "types": [], "detail": statement})
        term = stmts[-1]
        kind = terminator_kind(term)
        if kind == "assert":
            cond, message, args, _ = assert_parts(term)
            if message in OVERFLOW:
                if constant:
                    counts["const-eval overflow"] += 1
                    continue
                op = OVERFLOW[message]
                local = re.search(r"(_\d+)", cond)[1]
                if op in ("shl", "shr"):
                    shifted = [s for b in successors(term) for s in body.blocks[b]
                               if re.search(r"= Sh[lr]\(", s)]
                    types = []
                    if shifted:
                        inner = re.search(r"Sh[lr]\((.*)\);", shifted[0])[1]
                        types = [operand_type(x, body) for x in split_args(inner)]
                else:
                    types = binary_types(local, body) or [operand_type(a, body) for a in args]
                known = [t for t in types if t]
                if op not in ("shl", "shr") and known:
                    types = [known[0]] * len(types)
                consts = [re.fullmatch(r"const (\d+)_\w+", a)[1] for a in args if re.fullmatch(r"const \d+_\w+", a)]
                overflow.append((name, op, types, consts))
            elif message in UB_CHECKS:
                rows.append({"block": name, "line": "?", "op": UB_CHECKS[message], "types": [],
                             "detail": ub_provenance(cond, args, body)})
            elif message in SAME_ASSERTS:
                counts[SAME_ASSERTS[message]] += 1
            else:
                raise Unsupported(f"unrecognized MIR assert message in {item.name}: {message}")
        elif kind == "call" and name not in body.cleanup:
            _, callee, _, _ = split_call(term)
            if PANIC_CALLEES.match(callee):
                if name not in debug_panics:
                    counts["panic"] += 1
            elif UNWRAP_CALLEES.match(callee):
                counts["unwrap"] += 1
            elif k := inherit_kind(callee):
                rows.append({"block": name, "line": "?", "op": "callee", "types": [], "detail": f"{k}: {callee}"})
    by_op: dict[str, list] = {}
    for site in overflow:
        by_op.setdefault(site[1], []).append(site)
    for op, sites in by_op.items():
        for ordinal, (name, _, types, consts) in enumerate(sites):
            rows.append({"block": name, "line": locate(sources, span, op, ordinal, len(sites), consts),
                         "op": op, "types": types, "detail": ""})
    for row in debug:
        rows.append({k: row[k] for k in ("block", "line", "op", "types", "detail")})
    for row in rows:
        if row["line"] == "?" and span is not None:
            row["line"] = f"{span[0]}:{sources.line_of(span[0], span[1])}-{sources.line_of(span[0], span[2])}"
        elif row["line"] == "?":
            row["line"] = "macro"
        row["types"] = [t or "?" for t in row["types"]]
    rows.sort(key=lambda r: (_bb(r["block"]), r["op"]))
    return rows, counts


def build_table(items: list[Item], sources: Sources) -> Table:
    table = Table(scans=getattr(items, "scans", None))
    names: dict[str, int] = {}
    for item in sorted(items, key=lambda i: (i.crate, i.name)):
        name = item.name
        names[name] = names.get(name, 0) + 1
        if names[name] > 1:
            name = f"{name} #{names[name]}"
        table.items[name] = {"section": item.section, "crate": item.crate, "readers": list(item.readers)}
        table.texts[name] = item
        rows, counts = item_sites(item, sources)
        table.counts[name] = counts
        for row in rows:
            table.rows.append({"section": item.section, "crate": item.crate, "item": name, **row})
    return table


class Discovered(list):
    """Translator-read items, with the pinned whole-crate scan stacks of the reducer run."""

    scans: list | None = None


def reducer_items(mir: str) -> Discovered:
    reads = reducer_reads(mir)
    scans = reads.pop(-2)
    index = {start: (end, header, ctfe) for start, end, header, ctfe in item_index(mir)}
    items = Discovered()
    items.scans = sorted(scans)
    for start, who in reads.items():
        end, header, ctfe = index[start]
        items.append(Item("iroha_sumeragi", header.removesuffix(" {"), mir[start:end], ctfe, tuple(sorted(who))))
    return items


# --------------------------------------------------------------------------- release programs

# Each entry regenerates one translator's program from MIR in which the listed sites take
# their release-profile edge. A debug_assert site becomes `goto` to its success edge and
# the blocks only that edge reached are removed, exactly as -Cdebug-assertions=no omits them.
RELEASE_PROGRAMS = {
    "enter": {
        "module": "sumeragi_enter_mir",
        "output": LEAN / "ProfileSitesEnterReleaseProgram.lean",
        "namespace": ("Sumeragi.CompiledEnter", "Sumeragi.ProfileSites.EnterRelease"),
        "sites": [("iroha_sumeragi",
                   "fn round::<impl at crates/iroha_sumeragi/src/machine/round.rs>::enter_height"
                   "(_1: &mut Core, _2: u64, _3: bool) -> ()", "debug_assert")],
    },
}


def release_mir(mir: str, sites: list[tuple[str, str, str]], sources: Sources) -> str:
    index = item_index(mir)
    for crate, name, op in sites:
        hits = [(s, e, h) for s, e, h, c in index if normalize(h) == name and not c]
        if len(hits) != 1:
            raise Unsupported(f"release site item not unique: {name}")
        start, end, header = hits[0]
        item = Item(crate, header.removesuffix(" {"), mir[start:end])
        body = parse(item)
        debug = [r for r in debug_sites(item, body, sources, sources.span(item)) if r["op"] == op]
        if len(debug) != 1 or op != "debug_assert":
            raise Unsupported(f"release flip supports one debug_assert per item: {name}")
        text = item.text
        decision = debug[0]["block"]
        term = body.blocks[decision][-1]
        flipped_blocks = dict(body.blocks)
        flipped_blocks[decision] = body.blocks[decision][:-1] + [f"goto -> {debug[0]['success']};"]
        reach, todo = set(), ["bb0"]
        while todo:
            b = todo.pop()
            if b in reach:
                continue
            reach.add(b)
            todo += re.findall(r"\b(bb\d+)\b", flipped_blocks[b][-1])
        old = f"        {term}\n"
        if text.count(old) != 1:
            raise Unsupported(f"release flip target not unique in {name}")
        text = text.replace(old, f"        goto -> {debug[0]['success']};\n")
        for dead in sorted(set(body.blocks) - reach, key=_bb):
            text, n = re.subn(r"\n    " + dead + r"(?: \(cleanup\))?: \{\n(?:        [^\n]*\n)*    \}\n", "\n", text)
            if n != 1:
                raise Unsupported(f"cannot remove {dead} from {name}")
        text = re.sub(r"\n\n\n+", "\n\n", text)
        mir = mir[:start] + text + mir[end:]
        index = item_index(mir)
    return mir


def release_programs(mir: str, sources: Sources) -> dict[Path, str]:
    import importlib
    out = {}
    for spec in RELEASE_PROGRAMS.values():
        module = importlib.import_module(spec["module"])
        source = module.generate(release_mir(mir, spec["sites"], sources))
        old, new = spec["namespace"]
        if source.count(f"namespace {old}\n") != 1 or source.count(f"end {old}\n") != 1:
            raise Unsupported(f"unexpected namespace layout from {spec['module']}")
        source = source.replace(f"namespace {old}\n", f"namespace {new}\n").replace(f"end {old}\n", f"end {new}\n")
        header = (f"-- Generated by scripts/formal/sumeragi_profile_sites.py from the retained MIR with the\n"
                  f"-- release-profile edge taken at: {', '.join(n.split('::')[-1] + ' ' + o for _, n, o in spec['sites'])}.\n"
                  f"-- Translator: scripts/formal/{spec['module']}.py. Never edit by hand.\n")
        out[spec["output"]] = header + source
    return out


# --------------------------------------------------------------------------- pinned table

KEY = ("section", "crate", "item", "block", "op", "types", "detail")


def row_key(row: dict) -> tuple:
    return tuple(json.dumps(row[k]) for k in KEY)


def lean_theorems() -> set[str]:
    """Fully qualified names of the theorems in formal/lean/Sumeragi/*.lean."""
    names = set()
    for path in sorted(LEAN.glob("*.lean")):
        namespace = []
        for line in path.read_text(encoding="utf-8").splitlines():
            if m := re.match(r"namespace ([\w.]+)", line):
                namespace.append(m[1])
            elif m := re.match(r"end ([\w.]+)", line):
                if namespace and namespace[-1] == m[1]:
                    namespace.pop()
            elif m := re.match(r"(?:private )?theorem ([\w.']+)", line):
                names.add(".".join(namespace + [m[1]]))
    return names


def _saturating_capacity(item: Item, row: dict) -> str | None:
    """`v.len() - v.len().saturating_sub(w)`: the subtraction's operands are a `Vec::len` call
    and a `usize::saturating_sub` of an earlier `Vec::len` call on the same local, both through
    shared borrows, in a chain of blocks that does nothing else (`recent_headers_capacity`)."""
    body = parse(item)
    block = body.blocks[row["block"]]
    subs = [m for m in (re.fullmatch(r"_\d+ = SubWithOverflow\(copy (_\d+), copy (_\d+)\);", st) for st in block) if m]
    if len(subs) != 1:
        return "no single SubWithOverflow(copy, copy) in the site block"
    length, skip = subs[0].groups()

    def call(local, pattern):
        found = [(name, b) for name, b in body.blocks.items()
                 if (m := re.fullmatch(rf"{local} = {pattern} -> \[return: (bb\d+), unwind[^\]]*\];", b[-1]))]
        if len(found) != 1 or len(body.defs.get(local, [])) != 1:
            return None
        name, b = found[0]
        return name, re.fullmatch(rf"{local} = {pattern} -> \[return: (bb\d+), unwind[^\]]*\];", b[-1])

    second = call(length, r"std::vec::Vec::<([^>]+)>::len\(move (_\d+)\)")
    sat = call(skip, r"core::num::<impl usize>::saturating_sub\(move (_\d+), (?:copy|move) _\d+\)")
    if not second or not sat:
        return "operands are not one Vec::len call and one usize::saturating_sub call"
    first = call(sat[1][1], r"std::vec::Vec::<([^>]+)>::len\(move (_\d+)\)")
    if not first or first[1][1] != second[1][1]:
        return "the saturating_sub operand is not a Vec::len call on the same element type"
    borrows = {body.defs.get(first[1][2], [None])[0], body.defs.get(second[1][2], [None])[0]}
    if len(borrows) != 1 or not re.fullmatch(r"&_\d+", next(iter(borrows)) or ""):
        return "the two Vec::len calls do not borrow the same local"
    # first --return--> sat block --return--> second block --return--> site block, nothing else.
    if first[1][3] != sat[0] or sat[1][2] != second[0] or second[1][3] != row["block"]:
        return "the calls are not one straight chain into the site block"
    allowed = re.compile(r"Storage(?:Live|Dead)\(_\d+\);|" + re.escape(second[1][2]) + r" = &_\d+;")
    for name in (sat[0], second[0]):
        if any(not allowed.fullmatch(st) for st in body.blocks[name][:-1]):
            return f"{name} does more than the chain"
    return None


# FRAME_OVERHEAD as the validate-height translator folds it (ProfileSites.minimum_frame_fits).
FRAME_OVERHEAD = 5970122
# The u32 steps `ProfileSites.default_sizes_fit` proves: 16 * 1024 * 1024 (+ FRAME_OVERHEAD).
DEFAULT_SIZE_STEPS = {("Mul", 16, 1024), ("Mul", 16 * 1024, 1024), ("Add", 16 * 1024 * 1024, FRAME_OVERHEAD)}


def _constant_sizes(item: Item, row: dict) -> str | None:
    """The site is a checked u32 multiplication or addition whose operands are literals,
    FRAME_OVERHEAD or the result of such a step, and every step is one `default_sizes_fit`
    proves."""
    body = parse(item)

    def value(operand, depth=0):
        if m := re.fullmatch(r"const (\d+)_u32", operand):
            return int(m[1])
        if operand == "const pacemaker::FRAME_OVERHEAD":
            return FRAME_OVERHEAD
        m = re.fullmatch(r"(?:copy|move) (_\d+)", operand)
        if depth > 4 or not m or len(body.defs.get(m[1], [])) != 1:
            return None
        part = re.fullmatch(r"move \((_\d+)\.0: u32\)", body.defs[m[1]][0])
        if not part or len(body.defs.get(part[1], [])) != 1:
            return None
        return step(body.defs[part[1]][0], depth + 1)

    def step(rvalue, depth=0):
        m = re.fullmatch(r"(Mul|Add)WithOverflow\((.+), (.+)\)", rvalue)
        if not m:
            return None
        a, b = value(m[2], depth), value(m[3], depth)
        if a is None or b is None or (m[1], a, b) not in DEFAULT_SIZE_STEPS:
            return None
        return a * b if m[1] == "Mul" else a + b

    sites = [m[1] for st in body.blocks[row["block"]] if (m := re.fullmatch(r"_\d+ = (\w+WithOverflow\(.+\));", st))]
    if len(sites) != 1:
        return "no single checked operation in the site block"
    if step(sites[0]) is None:
        return f"{sites[0]} is not a step default_sizes_fit proves over constant operands"
    return None


def _replay_footprint(item: Item, row: dict) -> str | None:
    """The checked sum in replay_footprint_fits must use the two vote counts.

    Pin the complete straight-line prefix. A different receiver, callee or
    operand can keep the same block number and the same two usize types.
    """
    blocks = parse(item).blocks
    prefix = {
        "bb0": ["_4 = &((*_1).54: machine::votes::Pools);",
                "_3 = Pools::len(move _4) -> [return: bb1, unwind continue];"],
        "bb1": ["_6 = &(((*_1).70: machine::prepare_replay::PrepareReplay).0: std::vec::Vec<message::Vote>);",
                "_5 = std::vec::Vec::<Vote>::len(move _6) -> [return: bb2, unwind continue];"],
        "bb2": ["_7 = AddWithOverflow(copy _3, copy _5);",
                'assert(!move (_7.1: bool), "attempt to compute `{} + {}`, which would overflow", '
                "move _3, move _5) -> [success: bb3, unwind continue];"],
    }
    if row["block"] != "bb2" or any(blocks.get(k) != body for k, body in prefix.items()):
        return "expected live pool length plus replay vector length at entry"
    return None


def _read_only_by(*readers: str):
    def premise(item: Item, row: dict) -> str | None:
        if set(item.readers) != set(readers):
            return f"read by {sorted(item.readers)}, reviewed for {sorted(readers)} only"
        return None
    return premise


# Verdicts whose argument rests on a MIR shape: --check re-establishes it at every site.
PREMISES = {"recent-headers-capacity": _saturating_capacity, "default-sizes": _constant_sizes,
            "replay-footprint": _replay_footprint,
            "author-table": _read_only_by("sign_sites_mir")}


# not-covered: the site was reviewed and no Lean theorem in the repository covers it.
# syntactic-read: the only translators that read the item take a syntactic fact from it (a call's
# callee and operand provenance) that does not depend on the check, and no generated program
# executes the site; the premise pins those readers.
VERDICT_CLASSES = ("unreachable", "same-in-both", "reachable-harmless", "reachable-unknown",
                   "unreachable-validity", "syntactic-read", "not-covered")


def check(table: Table, pinned: dict, sections: set[str]) -> list[str]:
    problems = []
    verdicts = pinned.get("verdicts", {})
    theorems = lean_theorems()
    for vid, verdict in verdicts.items():
        if verdict.get("class") not in VERDICT_CLASSES:
            problems.append(f"verdict {vid}: unknown class {verdict.get('class')}")
        for name in verdict.get("lean", []):
            if name not in theorems:
                problems.append(f"verdict {vid}: Lean theorem {name} not found in formal/lean/Sumeragi")
    current = {row_key(r): r for r in table.rows if r["section"] in sections}
    pins = {row_key(r): r for r in pinned.get("sites", []) if r["section"] in sections}
    for key in sorted(set(current) - set(pins)):
        r = current[key]
        problems.append(f"new site: {r['item']} {r['block']} {r['op']} {r['types']} {r['detail']} ({r['line']})")
    for key in sorted(set(pins) - set(current)):
        r = pins[key]
        problems.append(f"site gone: {r['item']} {r['block']} {r['op']} {r['types']} {r['detail']}")
    for key in sorted(set(current) & set(pins)):
        if pins[key].get("verdict") not in verdicts:
            r = pins[key]
            problems.append(f"site without reviewed verdict: {r['item']} {r['block']} {r['op']}")
        elif (premise := PREMISES.get(pins[key]["verdict"])) and current[key]["item"] in table.texts:
            if (reason := premise(table.texts[current[key]["item"]], current[key])):
                problems.append(f"verdict {pins[key]['verdict']} premise fails at {current[key]['item']} "
                                f"{current[key]['block']}: {reason}")
    pinned_items = pinned.get("items", {})
    for name, info in table.items.items():
        if info["section"] in sections and name not in pinned_items:
            problems.append(f"new translator-read item: {name}")
    for name, info in pinned_items.items():
        if info["section"] in sections and name not in table.items:
            problems.append(f"translator-read item gone: {name}")
    if table.scans is not None and "reducer" in sections:
        for stack in sorted(set(table.scans) - set(pinned.get("scans", []))):
            problems.append(f"new whole-crate scan: {stack}")
        for stack in sorted(set(pinned.get("scans", [])) - set(table.scans)):
            problems.append(f"whole-crate scan gone: {stack}")
    moved = [k for k in set(current) & set(pins) if current[k]["line"] != pins[k]["line"]]
    if moved and not problems:
        print(f"note: source lines moved for {len(moved)} sites; review and run --refresh to update them")
    return problems


def refresh(table: Table, pinned: dict) -> dict:
    """Pin the current table. Unchanged sites keep their verdicts; others become unreviewed."""
    present = {info["section"] for info in table.items.values()}
    old = {row_key(r): r.get("verdict") for r in pinned.get("sites", [])}
    sites = [{**row, "verdict": old.get(row_key(row)) or "unreviewed"} for row in table.rows]
    # Sections not rebuilt keep their pins, except items a rebuilt section now reads.
    sites += [r for r in pinned.get("sites", []) if r["section"] not in present and r["item"] not in table.items]
    items = {n: v for n, v in pinned.get("items", {}).items() if v["section"] not in present and n not in table.items}
    items.update({name: {**info, "independent": table.counts[name]} for name, info in table.items.items()})
    scans = table.scans if table.scans is not None else pinned.get("scans", [])
    return {"note": pinned.get("note", ""), "verdicts": pinned.get("verdicts", {}), "scans": scans,
            "items": dict(sorted(items.items())), "sites": sites}


def markdown(table: Table, pinned: dict) -> str:
    verdicts = {row_key(r): r.get("verdict", "") for r in pinned.get("sites", [])}
    out = ["| # | crate | item | block | line | operation | operand types | verdict |",
           "| - | - | - | - | - | - | - | - |"]
    for k, row in enumerate(table.rows, 1):
        short = re.sub(r"^fn |\(_1.*$|<impl at crates/[\w/]+/(\w+\.rs)>", r"\1", row["item"])
        op = row["op"] + (f" ({row['detail']})" if row["detail"] else "")
        out.append(f"| {k} | {row['crate']} | `{short}` | {row['block']} | {row['line']} | {op} | "
                   f"{', '.join(row['types'])} | {verdicts.get(row_key(row), 'unreviewed')} |")
    totals: dict[str, int] = {}
    for counts in table.counts.values():
        for key, value in counts.items():
            totals[key] = totals.get(key, 0) + value
    out.append("")
    out.append("Profile-independent checks in the same items (counted): "
               + ", ".join(f"{k} {v}" for k, v in totals.items()) + f"; items scanned: {len(table.items)}.")
    return "\n".join(out)


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--refresh", action="store_true")
    mode.add_argument("--table", action="store_true", help="print the site table as Markdown")
    parser.add_argument("--mir", type=Path, help="retained iroha_sumeragi library MIR (default: compile)")
    core = parser.add_mutually_exclusive_group()
    core.add_argument("--core-mir", type=Path, help="retained iroha_core library MIR (node section)")
    core.add_argument("--compile-core", action="store_true",
                      help="emit the iroha_core MIR with the gate's flags (node section)")
    args = parser.parse_args(argv)
    mir = args.mir.read_text(encoding="utf-8") if args.mir else reader.compile_mir()
    if args.compile_core:
        with tempfile.TemporaryDirectory(prefix="sumeragi-profile-sites-") as temp:
            args.core_mir = Path(temp) / "node.mir"
            reader.compile_library("iroha_core", args.core_mir)
            return run(args, mir)
    return run(args, mir)


def run(args, mir: str) -> None:
    sources = Sources()
    sources.note_closures(mir)
    items = reducer_items(mir)
    sections = {"reducer"}
    if args.core_mir:
        extra = core_items(args.core_mir, mir)
        for item in extra:
            sources.note_closures(item.text)
        items = with_node_items(items, extra)
        sections.add("node")
    table = build_table(items, sources)
    pinned = json.loads(PIN.read_text(encoding="utf-8")) if PIN.is_file() else {}
    if args.table:
        print(markdown(table, pinned))
        return
    if args.refresh:
        PIN.write_text(json.dumps(refresh(table, pinned), indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        for path, source in release_programs(mir, sources).items():
            path.write_text(source, encoding="utf-8")
        return
    problems = check(table, pinned, sections)
    for path, source in release_programs(mir, sources).items():
        if not path.is_file() or path.read_text(encoding="utf-8") != source:
            problems.append(f"release-path program differs: {path.name}")
    if problems:
        raise SystemExit("Profile-dependent sites differ from the pinned table:\n  " + "\n  ".join(problems))
    listed = sum(1 for r in table.rows if r["section"] in sections)
    print(f"{listed} profile-dependent sites in {len(table.items)} translator-read items match the pinned "
          f"table ({', '.join(sorted(sections))}).")
    if "node" not in sections:
        print("note: node section (iroha_core translators) not checked (no --core-mir)")


def with_node_items(items: list[Item], extra: list[Item]) -> list[Item]:
    """Add the node translators' items; an item a reducer translator also reads stays in `reducer`."""
    known = {(i.crate, i.header) for i in items}
    merged = list(items) + [i for i in extra if (i.crate, i.header) not in known]
    out = Discovered(_merge(i, extra) for i in merged)
    out.scans = getattr(items, "scans", None)
    return out


def _merge(item: Item, extra: list[Item]) -> Item:
    readers = set(item.readers)
    for other in extra:
        if (other.crate, other.header) == (item.crate, item.header):
            readers |= set(other.readers)
    return Item(item.crate, item.header, item.text, item.ctfe, tuple(sorted(readers)), item.section)


if __name__ == "__main__":
    main()
