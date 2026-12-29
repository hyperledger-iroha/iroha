#!/usr/bin/env python3
"""Compile the reducer's certificate cache from the pinned rustc MIR.

`CertCache` (`machine/mod.rs`) holds certificate digests only. A hit in
`verify_qc_cached` or `verify_tc_cached` skips the aggregate verifier, so the
soundness of every certificate the Core accepts from the cache rests on what
was inserted since the last `reset`. This translator reads the complete normal
basic blocks of

* `CertCache::{hit, contains, insert, reset}` and the `hit` closure,
* `Core::verify_qc_cached`, `Core::verify_tc_cached` and `Core::cache_cert_qc`,

and checks them against reviewed templates. The comparisons that decide the
result (the cap test, the eviction test, the epoch and height guards) are read
from the MIR and emitted into the generated Lean program, so changing one of
them changes the program or fails the check. Every other instruction, block,
terminator and call must match its template exactly: a changed, added, dropped
or reordered statement fails with `Unsupported`.

It also scans every function of the reducer for references to `Core.cert_cache`
and calls of the cache's mutating methods, and fails unless the set of sites is
exactly the reviewed inventory (`CACHE_EXPECTED['sites']`). Each insert site is classified by the
check that guards it; `restore_round`'s two insert sites (the lock and parent
CommitQC through `cache_cert_qc`, and the high TC digest) are checked block by
block from the function entry, so the inserts are reached only after
`record_matches_tip(&record)` returned true and a signer exists.

Debug-scope and storage markers are skipped. Cleanup blocks and unwind edges are
not interpreted: the results concern normal returns.

The module also holds the MIR reading helpers shared by
`sumeragi_learn_mir.py` and `sumeragi_justify_mir.py`.
"""
from __future__ import annotations

import argparse
from functools import lru_cache
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_reducer_mir as reader  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCertCacheProgram.lean"
MACHINE = "crates/iroha_sumeragi/src/machine/"
# Structs whose field projections are spelled `Struct.field` in the normalized programs.
STRUCTS = ("Core", "CertCache", "Qc", "TimeoutCert", "Proposal", "Held", "TcEntry", "SafetyRecord",
           "HeightConfig", "EpochConfig", "TimeoutVote", "Vote", "Status")


def require(test, detail):
    if not test:
        raise Unsupported(f"justify MIR: {detail}")


# ---------------------------------------------------------------------------
# Shared MIR reading

_CONST = re.compile(r"^const (.+?): (.+) = \{$", re.M)
_DECL = re.compile(r" *(?:debug .+;|let (?:mut )?_\d+: .+;|scope \d+ \{|\}|)")


@lru_cache(maxsize=4)
def functions(mir):
    """Every `fn` item as (full name, params, ret, body text), in file order.

    rustc emits a `const fn` twice (CTFE and runtime body) under one name, so names
    are not unique; lookups below require a unique (name, parameters) match."""
    out = []
    for m in re.finditer(r"^fn .*$", mir, re.M):
        name, params, result = reader.function_header(m[0])
        end = mir.find("\n}\n", m.end())
        require(end >= 0, f"unterminated {name}")
        out.append((name, params, result, mir[m.end():end + 2]))
    require(len(re.findall(r"^fn ", mir, re.M)) == len(out), "unparsed function header")
    return tuple(out)


@lru_cache(maxsize=4)
def closures(mir):
    """Closure source locations -> the closure item name (owner::{closure#N})."""
    out = {}
    for name, params, _, _ in functions(mir):
        if "{closure#" not in name.rsplit("::", 1)[-1] and not re.search(r"::\{closure#\d+\}$", name):
            continue
        loc = re.search(r"\{closure@([^}]+)\}", params)
        if not loc:
            continue
        short = re.sub(r"^[\w:]*<impl at [^>]+>::", "", name)
        out.setdefault(loc[1], set()).add(short)
    return {loc: names.pop() for loc, names in out.items() if len(names) == 1}


def find(mir, path, name, params=None):
    """The unique method `name` of the impl block in `path` (optionally with exact params)."""
    hits = []
    for full, ps, ret, body in functions(mir):
        m = re.fullmatch(r"[\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::(.+)", full)
        if m and m[1] == name and (params is None or ps == params):
            hits.append((full, ps, ret, body))
    require(len(hits) == 1, f"expected one {path}::{name}, found {len(hits)}")
    return hits[0]


def find_free(mir, name, params=None):
    hits = [(full, ps, ret, body) for full, ps, ret, body in functions(mir)
            if full == name and (params is None or ps == params)]
    require(len(hits) == 1, f"expected one free fn {name}, found {len(hits)}")
    return hits[0]


def promoted(mir, owner, index):
    """The body of a promoted constant of `owner` (a method name suffix)."""
    pattern = re.compile(r"^const ([\w:]*<impl at [^>]+>::" + re.escape(owner) + r"::promoted\["
                         + str(index) + r"\]): (.+) = \{$", re.M)
    hits = list(pattern.finditer(mir))
    require(len(hits) == 1, f"promoted {owner}[{index}]")
    end = mir.find("\n}\n", hits[0].end())
    body = mir[hits[0].end():end]
    rows = [line.strip() for line in body.splitlines()
            if line.strip() and not _DECL.fullmatch(line) and not line.strip().startswith("bb")
            and line.strip() != "}"]
    return hits[0][2] + ": " + " ".join(rows)


def parse(params, body, name="?"):
    """Locals' declared types, normal blocks (storage markers dropped) and cleanup labels."""
    lines = body.splitlines()
    start = next((i for i, line in enumerate(lines) if re.match(r"    bb\d+", line)), None)
    require(start is not None, f"no blocks in {name}")
    types = {}
    for raw in re.split(r", (?=_\d+: )", params) if params else []:
        m = re.fullmatch(r"(_\d+): (.+)", raw)
        require(m, f"parameter {raw} of {name}")
        types[m[1]] = m[2]
    for line in lines[:start]:
        require(_DECL.fullmatch(line), f"{name} declaration {line}")
        if m := re.fullmatch(r" +let (?:mut )?(_\d+): (.+);", line):
            types[m[1]] = m[2]
    normal, cleanup = {}, set()
    i = start
    while i < len(lines):
        if not lines[i] or lines[i] == "}":
            i += 1
            continue
        header = re.fullmatch(r"    (bb\d+)( \(cleanup\))?: \{", lines[i])
        require(header, f"{name}: {lines[i]}")
        label = header[1]
        require(label not in normal and label not in cleanup, f"duplicate {name} {label}")
        rows = []
        i += 1
        while i < len(lines) and lines[i] != "    }":
            require(re.fullmatch(r"        \S.*;", lines[i]), f"{name} {label}: {lines[i]}")
            if not re.fullmatch(r"        Storage(?:Live|Dead)\(_\d+\);", lines[i]):
                rows.append(lines[i].strip())
            i += 1
        require(i < len(lines) and rows, f"unfinished {name} {label}")
        if header[2]:
            cleanup.add(label)
        else:
            normal[label] = rows
        i += 1
    require("bb0" in normal, f"no normal entry block in {name}")
    return types, normal, cleanup


def _base(typ):
    """`&mut machine::Core` -> `Core`; generic arguments are dropped."""
    t = re.sub(r"^&(?:mut )?", "", typ.strip())
    t = re.sub(r"<.*$", "", t)
    return t.rsplit("::", 1)[-1]


def _balanced(text, start):
    """Index just past the parenthesised group that opens at text[start] == '('."""
    depth = 0
    for i in range(start, len(text)):
        if text[i] == "(":
            depth += 1
        elif text[i] == ")":
            depth -= 1
            if depth == 0:
                return i + 1
    raise Unsupported("justify MIR: unbalanced projection")


@lru_cache(maxsize=4)
def _layouts(mir):
    return {}


def layout(mir, typ):
    """Field order from rustc's named aggregates, or None when no unique layout is emitted."""
    cache = _layouts(mir)
    if typ not in cache:
        try:
            # The offline safety-record reader declares a different Held.
            owner = {"Proposal": "message::Proposal", "Held": "machine::Held"}.get(typ, typ)
            cache[typ] = reader.fields(mir, owner)
        except Unsupported:
            cache[typ] = None
    return cache[typ]


def rename_fields(text, types, mir, structs):
    """Rewrite `((*_k).n: T)` and `(_k.n: T)` for locals of a known struct type to `S.field`."""
    out = []
    i = 0
    pattern = re.compile(r"\(\(\*(_\d+)\)\.(\d+): |\((_\d+)\.(\d+): ")
    while True:
        m = pattern.search(text, i)
        if not m:
            out.append(text[i:])
            break
        local = m[1] or m[3]
        index = int(m[2] or m[4])
        struct = _base(types.get(local, ""))
        deref = m[1] is not None
        typ = types.get(local, "")
        is_ref = typ.startswith("&")
        if struct in structs and deref == is_ref and layout(mir, struct) is not None:
            if struct == "Held":
                require(typ in ("machine::Held", "&machine::Held", "&mut machine::Held"),
                        f"unexpected Held owner {typ}")
            names = {v: k for k, v in layout(mir, struct).items()}
            require(index in names, f"{struct} has no field {index}")
            end = _balanced(text, m.start())
            out.append(text[i:m.start()] + f"{struct}.{names[index]}")
            i = end
        else:
            out.append(text[i:m.end()])
            i = m.end()
    return "".join(out)


def normalize(mir, params, ret, body, name="?", structs=STRUCTS):
    """Return type, then one line per normal block with every instruction, aliased."""
    types, normal, _ = parse(params, body, name)
    locs = closures(mir)
    text = ret + "\n" + "\n".join(f"{label}: " + " ".join(rows) for label, rows in normal.items())
    text = rename_fields(text, types, mir, set(structs))

    def closure(m):
        require(m[1] in locs, f"unresolved closure {m[1]}")
        return "{closure " + locs[m[1]] + "}"

    text = re.sub(r"\{closure@([^}]+)\}", closure, text)
    text = re.sub(r" -> \[return: (bb\d+), unwind(?: continue|: bb\d+| unreachable)\];", r" => \1;", text)
    text = re.sub(r" -> \[success: (bb\d+), unwind(?: continue|: bb\d+| unreachable)\];", r" success \1;", text)
    text = text.replace('"misaligned pointer dereference: address must be a multiple of {} but is {}"',
                        '"misaligned"')
    text = text.replace("std::option::Option", "@Option").replace("std::vec::Vec", "@Vec")
    require(" unwind" not in text.replace("unwind_safe", ""), f"unnormalized unwind edge in {name}")
    return text


def program(mir, path, name, params=None, structs=STRUCTS):
    full, ps, ret, body = find(mir, path, name, params)
    return normalize(mir, ps, ret, body, name, structs)


def dump(mir, name):
    """Scratch: normalize every function whose name ends with `name`."""
    out = []
    for full, ps, ret, body in functions(mir):
        if full.endswith("::" + name) or full == name:
            out.append(full + "\n" + normalize(mir, ps, ret, body, full, STRUCTS))
    return "\n\n".join(out)


def check_templates(actual, expected, what):
    require(actual.keys() == expected.keys(), f"incomplete {what} programs")
    for key, text in actual.items():
        if text != expected[key]:
            raise Unsupported(f"justify MIR: unreviewed {what} MIR: {key}")


def extract(text, pattern, what, choices):
    """Read one comparison operator at a unique site and replace it by `@what`."""
    hits = list(re.finditer(pattern, text))
    require(len(hits) == 1, f"comparison site {what}")
    op = hits[0][1]
    require(op in choices, f"comparison {what} = {op}")
    return text[:hits[0].start(1)] + "@" + what + text[hits[0].end(1):], op


def cli(doc, generate_fn, output, banner, argv=None):
    parser = argparse.ArgumentParser(description=doc)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--mir", type=Path, help="use retained reducer library MIR")
    args = parser.parse_args(argv)
    try:
        source = args.mir.read_text(encoding="utf-8") if args.mir else reader.compile_mir()
        expected = generate_fn(source)
        previous = output.read_text(encoding="utf-8") if output.exists() else None
        if args.write:
            if expected != previous:
                output.write_text(expected, encoding="utf-8")
        elif expected != previous:
            raise Unsupported(f"generated {output.name} differs")
    except Unsupported as error:
        print(error)
        return 1
    print(banner)
    return 0



# ---------------------------------------------------------------------------
# Region checks for large functions

def region(mir, path, name, labels, params=None, structs=STRUCTS, shared=()):
    """Normalized text of the listed normal blocks of a large function.

    Fails unless every predecessor (in the complete normal CFG) of a listed block other
    than `bb0` and the `shared` exits is itself listed: the region is entered only at the
    function entry, so every path to a block in it runs the listed blocks from `bb0`.
    Shared exits (an `unreachable` block, the final drop and return) may also be reached
    from outside; their text is still checked."""
    full, ps, ret, body = find(mir, path, name, params)
    text = normalize(mir, ps, ret, body, name, structs)
    rows = dict(line.split(": ", 1) for line in text.splitlines()[1:])
    wanted = set(labels)
    require(wanted <= rows.keys(), f"{name}: missing region blocks {sorted(wanted - rows.keys())}")
    guarded = wanted - {"bb0"} - set(shared)
    for label, row in rows.items():
        targets = set(re.findall(r"\b(bb\d+)\b", _terminator(row)))
        if label not in wanted and targets & guarded:
            raise Unsupported(f"justify MIR: {name}: {label} enters the region at {sorted(targets & guarded)}")
    return ret + "\n" + "\n".join(f"{label}: {rows[label]}" for label in labels)


def _terminator(row):
    """The last instruction of a normalized block (its terminator)."""
    parts = [p for p in row.split("; ") if p]
    return parts[-1] if parts else row


# ---------------------------------------------------------------------------
# Cache programs

CACHE_METHODS = {
    "hit": ("mod.rs", "hit", "_1: &mut CertCache, _2: &Hash32"),
    "hitPosition": ("mod.rs", "hit::{closure#0}", None),
    "contains": ("mod.rs", "contains", "_1: &CertCache, _2: &Hash32"),
    "insert": ("mod.rs", "insert", "_1: &mut CertCache, _2: Hash32"),
    "reset": ("mod.rs", "reset", "_1: &mut CertCache, _2: usize"),
    "verifyQc": ("mod.rs", "verify_qc_cached", "_1: &mut Core, _2: &Qc"),
    "verifyTc": ("mod.rs", "verify_tc_cached", "_1: &mut Core, _2: &TimeoutCert"),
    "highCached": ("mod.rs", "verify_tc_cached::{closure#0}", None),
    "cacheQc": ("mod.rs", "cache_cert_qc", "_1: &mut Core, _2: &Qc"),
    "formTc": ("timeout.rs", "try_form_tc", "_1: &mut Core, _2: u64"),
    "formQc": ("votes.rs", "try_form_qc", "_1: &mut Core, _2: &Vote"),
}

RESTORE_SHARED = ("bb12", "bb69", "bb70")
RESTORE_REGION = ["bb0", "bb1", "bb2", "bb3", "bb4", "bb5", "bb6", "bb7", "bb8", "bb9", "bb10", "bb11",
                  "bb12", "bb13", "bb14", "bb15", "bb16", "bb86", "bb87", "bb88", "bb69", "bb70"]


def cache_programs(mir):
    out = {}
    for alias, (file, name, params) in CACHE_METHODS.items():
        out[alias] = program(mir, MACHINE + file, name, params)
    out["restore"] = region(mir, MACHINE + "restart.rs", "restore_round", RESTORE_REGION,
                            "_1: &mut Core, _2: SafetyRecord", shared=RESTORE_SHARED)
    out["formQcKind"] = promoted(mir, "try_form_qc", 0)
    return out


def sites(mir):
    """Every statement of the reducer that names the certificate cache or `cache_cert_qc`."""
    out = []
    index = layout(mir, "Core")["cert_cache"]
    for full, ps, ret, body in functions(mir):
        short = re.sub(r"^[\w:]*<impl at ([\w/.]+):\d+:\d+: \d+:\d+>::", lambda m: m[1].rsplit("/", 1)[-1] + "::", full)
        for line in body.splitlines():
            row = line.strip()
            if ("CertCache" in row or "cache_cert_qc" in row) and not row.startswith(("let ", "debug ", "scope ")):
                row = re.sub(r"_\d+", "_", row)
                row = re.sub(r" -> \[return: bb\d+, unwind(?: continue|: bb\d+)\];", ";", row)
                row = row.replace(f"((*_).{index}: machine::CertCache)", "Core.cert_cache")
                out.append(f"{short} | {row}")
    return out


OPERATORS = {
    # (program, pattern with one group, name, allowed operators)
    "capZero": ("insert", r"_3 = (Eq|Ne)\(move _4, const 0_usize\)", ("Eq", "Ne")),
    "evict": ("insert", r"_11 = (Gt|Ge|Lt|Le)\(move _12, move _14\)", ("Gt", "Ge", "Lt", "Le")),
    "qcEpoch": ("verifyQc", r"_8 = <EpochId as PartialEq>::(ne|eq)\(move _9, move _10\)", ("ne", "eq")),
    "tcHeight": ("verifyTc", r"_4 = (Ne|Eq)\(move _5, move _6\)", ("Ne", "Eq")),
    "tcEpoch": ("verifyTc", r"_7 = <EpochId as PartialEq>::(ne|eq)\(move _8, move _9\)", ("ne", "eq")),
}


def extracted(mir):
    """The cache programs with each deciding comparison replaced by its `@name`."""
    actual = cache_programs(mir)
    ops = {}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = extract(actual[owner], pattern, name, choices)
    actual["sites"] = "\n".join(sites(mir))
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison read from the MIR (OPERATORS).
CACHE_EXPECTED = {
    'hit': """bool
bb0: _4 = &CertCache.set; _3 = BTreeSet::<Hash32>::contains::<Hash32>(move _4, copy _2) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _8 = &CertCache.order; _7 = VecDeque::<Hash32>::iter(move _8) => bb4;
bb3: _0 = const false; goto -> bb10;
bb4: _6 = &mut _7; _10 = &_2; _9 = {closure hit::{closure#0}} { digest: move _10 }; _5 = <std::collections::vec_deque::Iter<'_, Hash32> as Iterator>::position::<{closure hit::{closure#0}}>(move _6, move _9) => bb5;
bb5: _11 = discriminant(_5); switchInt(move _11) -> [1: bb6, 0: bb9, otherwise: bb11];
bb6: _12 = copy ((_5 as Some).0: usize); _14 = &mut CertCache.order; _13 = VecDeque::<Hash32>::remove(move _14, copy _12) => bb7;
bb7: _15 = discriminant(_13); switchInt(move _15) -> [1: bb8, 0: bb9, otherwise: bb11];
bb8: _16 = copy ((_13 as Some).0: types::Hash32); _18 = &mut CertCache.order; _17 = VecDeque::<Hash32>::push_back(move _18, copy _16) => bb9;
bb9: _0 = const true; goto -> bb10;
bb10: return;
bb11: unreachable;""",
    'hitPosition': """bool
bb0: _3 = &_2; _4 = no_retag copy ((*_1).0: &&types::Hash32); _0 = <&Hash32 as PartialEq>::eq(move _3, copy _4) => bb1;
bb1: return;""",
    'contains': """bool
bb0: _3 = &CertCache.set; _0 = BTreeSet::<Hash32>::contains::<Hash32>(move _3, copy _2) => bb1;
bb1: return;""",
    'insert': """()
bb0: _4 = copy CertCache.cap; _3 = @capZero(move _4, const 0_usize); switchInt(move _3) -> [0: bb1, otherwise: bb10];
bb1: _6 = &_2; _5 = CertCache::hit(copy _1, copy _6) => bb2;
bb2: switchInt(move _5) -> [0: bb3, otherwise: bb10];
bb3: _8 = &mut CertCache.set; _7 = BTreeSet::<Hash32>::insert(move _8, copy _2) => bb4;
bb4: _10 = &mut CertCache.order; _9 = VecDeque::<Hash32>::push_back(move _10, copy _2) => bb5;
bb5: _13 = &CertCache.order; _12 = VecDeque::<Hash32>::len(move _13) => bb6;
bb6: _14 = copy CertCache.cap; _11 = @evict(move _12, move _14); switchInt(move _11) -> [0: bb10, otherwise: bb7];
bb7: _16 = &mut CertCache.order; _15 = VecDeque::<Hash32>::pop_front(move _16) => bb8;
bb8: _17 = discriminant(_15); switchInt(move _17) -> [1: bb9, 0: bb10, otherwise: bb11];
bb9: _18 = copy ((_15 as Some).0: types::Hash32); _20 = &mut CertCache.set; _21 = &_18; _19 = BTreeSet::<Hash32>::remove::<Hash32>(move _20, copy _21) => bb10;
bb10: return;
bb11: unreachable;""",
    'reset': """()
bb0: _4 = &mut CertCache.set; _3 = BTreeSet::<Hash32>::clear(move _4) => bb1;
bb1: _6 = &mut CertCache.order; _5 = VecDeque::<Hash32>::clear(move _6) => bb2;
bb2: CertCache.cap = copy _2; return;""",
    'verifyQc': """bool
bb0: _5 = &(*_1); _6 = copy Qc.height; _4 = Core::config(move _5, move _6) => bb1;
bb1: _7 = discriminant(_4); switchInt(move _7) -> [1: bb2, 0: bb3, otherwise: bb26];
bb2: _3 = copy ((_4 as Some).0: &types::HeightConfig); _9 = &Qc.epoch; _32 = no_retag copy HeightConfig.epoch; _35 = copy (_32.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _43 = copy _35 as *const () (PtrToPtr); _44 = copy _43 as usize (Transmute); _45 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _46 = BitAnd(copy _44, copy _45); _47 = Eq(copy _46, const 0_usize); assert(copy _47, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _44) success bb23;
bb3: _0 = const false; goto -> bb21;
bb4: switchInt(move _8) -> [0: bb5, otherwise: bb8];
bb5: _33 = no_retag copy HeightConfig.epoch; _36 = copy (_33.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _38 = copy _36 as *const () (PtrToPtr); _39 = copy _38 as usize (Transmute); _40 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _41 = BitAnd(copy _39, copy _40); _42 = Eq(copy _41, const 0_usize); assert(copy _42, "misaligned", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _39) success bb22;
bb6: switchInt(move _11) -> [0: bb8, otherwise: bb7];
bb7: _34 = no_retag copy Core.crypto; _37 = copy (_34.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _15 = &(*_37); _14 = Qc::digest(copy _2, copy _15) => bb9;
bb8: _0 = const false; goto -> bb21;
bb9: _17 = &mut Core.cert_cache; _18 = &_14; _16 = CertCache::hit(move _17, copy _18) => bb10;
bb10: switchInt(move _16) -> [0: bb12, otherwise: bb11];
bb11: _0 = const true; goto -> bb21;
bb12: _19 = copy Qc.height; _22 = &(*_1); _21 = Core::config(move _22, copy _19) => bb13;
bb13: _23 = discriminant(_21); switchInt(move _23) -> [1: bb14, 0: bb15, otherwise: bb26];
bb14: _20 = copy ((_21 as Some).0: &types::HeightConfig); _29 = &(*_1); _28 = Core::verifier(move _29, copy _20) => bb16;
bb15: _0 = const false; goto -> bb21;
bb16: _27 = &_28; _26 = Verifier::<'_>::verify_qc(move _27, copy _2) => bb17;
bb17: _25 = &_26; _24 = std::result::Result::<(), CertError>::is_ok(move _25) => bb18;
bb18: switchInt(copy _24) -> [0: bb20, otherwise: bb19];
bb19: _31 = &mut Core.cert_cache; _30 = CertCache::insert(move _31, copy _14) => bb20;
bb20: _0 = copy _24; goto -> bb21;
bb21: return;
bb22: _53 = copy _36 as *const () (PtrToPtr); _54 = copy _53 as usize (Transmute); _55 = Eq(copy _54, const 0_usize); _56 = BitAnd(copy _55, const true); _57 = Not(copy _56); assert(copy _57, "null reference produced") success bb25;
bb23: _48 = copy _35 as *const () (PtrToPtr); _49 = copy _48 as usize (Transmute); _50 = Eq(copy _49, const 0_usize); _51 = BitAnd(copy _50, const true); _52 = Not(copy _51); assert(copy _52, "null reference produced") success bb24;
bb24: _10 = &((*_35).1: types::EpochId); _8 = <EpochId as PartialEq>::@qcEpoch(move _9, move _10) => bb4;
bb25: _12 = &(*_36); _13 = copy Qc.height; _11 = EpochConfig::contains(move _12, move _13) => bb6;
bb26: unreachable;""",
    'verifyTc': """bool
bb0: _3 = copy Core.awaiting; switchInt(move _3) -> [0: bb1, otherwise: bb4];
bb1: _5 = copy TimeoutCert.height; _6 = copy Core.height; _4 = @tcHeight(move _5, move _6); switchInt(move _4) -> [0: bb2, otherwise: bb4];
bb2: _8 = &TimeoutCert.epoch; _38 = no_retag copy (Core.cfg.0: std::boxed::Box<types::EpochConfig>); _42 = copy (_38.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _46 = copy _42 as *const () (PtrToPtr); _47 = copy _46 as usize (Transmute); _48 = Sub(const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _49 = BitAnd(copy _47, copy _48); _50 = Eq(copy _49, const 0_usize); assert(copy _50, "misaligned", const <types::EpochId as std::mem::SizedTypeProperties>::ALIGN, copy _47) success bb23;
bb3: switchInt(move _7) -> [0: bb5, otherwise: bb4];
bb4: _0 = const false; goto -> bb22;
bb5: _39 = no_retag copy Core.crypto; _43 = copy (_39.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _11 = &(*_43); _10 = TimeoutCert::digest(copy _2, copy _11) => bb6;
bb6: _13 = &mut Core.cert_cache; _14 = &_10; _12 = CertCache::hit(move _13, copy _14) => bb7;
bb7: switchInt(move _12) -> [0: bb9, otherwise: bb8];
bb8: _0 = const true; goto -> bb22;
bb9: _17 = &TimeoutCert.high_pqc; _16 = @Option::<Qc>::as_ref(move _17) => bb10;
bb10: _40 = no_retag copy Core.crypto; _44 = copy (_40.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _19 = &(*_44); _20 = &Core.cert_cache; _18 = {closure verify_tc_cached::{closure#0}} { self: move _19 }; _15 = @Option::<&Qc>::is_some_and::<{closure verify_tc_cached::{closure#0}}>(move _16, move _18) => bb11;
bb11: _22 = &(*_1); _23 = &Core.cfg; _21 = Core::verifier(move _22, copy _23) => bb12;
bb12: switchInt(copy _15) -> [0: bb14, otherwise: bb13];
bb13: _25 = &_21; _24 = Verifier::<'_>::verify_tc_with_verified_high_qc(move _25, copy _2) => bb15;
bb14: _26 = &_21; _24 = Verifier::<'_>::verify_tc(move _26, copy _2) => bb15;
bb15: _28 = &_24; _27 = std::result::Result::<(), CertError>::is_ok(move _28) => bb16;
bb16: switchInt(copy _27) -> [0: bb21, otherwise: bb17];
bb17: _29 = &TimeoutCert.high_pqc; _30 = discriminant((*_29)); switchInt(move _30) -> [1: bb18, 0: bb20, otherwise: bb25];
bb18: _31 = &(((*_29) as Some).0: message::Qc); _41 = no_retag copy Core.crypto; _45 = copy (_41.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _33 = &(*_45); _32 = Qc::digest(copy _31, copy _33) => bb19;
bb19: _35 = &mut Core.cert_cache; _34 = CertCache::insert(move _35, copy _32) => bb20;
bb20: _37 = &mut Core.cert_cache; _36 = CertCache::insert(move _37, copy _10) => bb21;
bb21: _0 = copy _27; goto -> bb22;
bb22: return;
bb23: _51 = copy _42 as *const () (PtrToPtr); _52 = copy _51 as usize (Transmute); _53 = Eq(copy _52, const 0_usize); _54 = BitAnd(copy _53, const true); _55 = Not(copy _54); assert(copy _55, "null reference produced") success bb24;
bb24: _9 = &((*_42).1: types::EpochId); _7 = <EpochId as PartialEq>::@tcEpoch(move _8, move _9) => bb3;
bb25: unreachable;""",
    'highCached': """bool
bb0: _5 = no_retag copy (_1.1: &machine::CertCache); _6 = no_retag copy (_1.0: &dyn crypto::Crypto); _4 = Qc::digest(copy _2, copy _6) => bb1;
bb1: _3 = &_4; _0 = CertCache::contains(copy _5, copy _3) => bb2;
bb2: return;""",
    'cacheQc': """()
bb0: _7 = no_retag copy Core.crypto; _8 = copy (_7.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _4 = &(*_8); _3 = Qc::digest(copy _2, copy _4) => bb1;
bb1: _6 = &mut Core.cert_cache; _5 = CertCache::insert(move _6, copy _3) => bb2;
bb2: return;""",
    'formTc': """()
bb0: _44 = const false; _5 = &Core.high_tc; _4 = @Option::<TimeoutCert>::as_ref(move _5) => bb1;
bb1: _7 = &_2; _6 = {closure try_form_tc::{closure#0}} { view: move _7 }; _3 = @Option::<&TimeoutCert>::is_none_or::<{closure try_form_tc::{closure#0}}>(move _4, move _6) => bb2;
bb2: switchInt(move _3) -> [0: bb23, otherwise: bb3];
bb3: _13 = &Core.timeouts; _12 = <@Vec<@Option<TimeoutVote>> as Deref>::deref(move _13) => bb4;
bb4: _11 = core::slice::<impl [@Option<TimeoutVote>]>::iter(copy _12) => bb5;
bb5: _10 = <std::slice::Iter<'_, @Option<TimeoutVote>> as Iterator>::flatten(move _11) => bb6;
bb6: _15 = &_2; _14 = {closure try_form_tc::{closure#1}} { view: move _15 }; _9 = <std::iter::Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>> as Iterator>::filter::<{closure try_form_tc::{closure#1}}>(move _10, move _14) => bb7;
bb7: _8 = <Filter<std::iter::Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>>, {closure try_form_tc::{closure#1}}> as Iterator>::collect::<@Vec<&TimeoutVote>>(move _9) => bb8;
bb8: _18 = &_8; _17 = @Vec::<&TimeoutVote>::len(move _18) => bb9;
bb9: _20 = &(Core.cfg.1: types::Committee); _19 = Committee::q(move _20) => bb10;
bb10: _16 = Ge(move _17, move _19); switchInt(move _16) -> [0: bb22, otherwise: bb11];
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
    'formQc': """()
bb0: _44 = const false; _4 = &Vote.kind; _5 = const machine::votes::<impl machine::Core>::try_form_qc::promoted[0]; _3 = <VoteKind as PartialEq>::eq(move _4, move _5) => bb1;
bb1: switchInt(move _3) -> [0: bb5, otherwise: bb2];
bb2: _8 = &Core.high_pqc; _7 = @Option::<Qc>::as_ref(move _8) => bb3;
bb3: _9 = {closure try_form_qc::{closure#0}} { x: copy _2 }; _6 = @Option::<&Qc>::is_some_and::<{closure try_form_qc::{closure#0}}>(move _7, move _9) => bb4;
bb4: switchInt(move _6) -> [0: bb5, otherwise: bb27];
bb5: _11 = &Core.votes; _10 = Pools::matching(move _11, copy _2) => bb6;
bb6: _13 = &(Core.cfg.1: types::Committee); _12 = Committee::q(move _13) => bb7;
bb7: _16 = &_10; _15 = @Vec::<&Vote>::len(move _16) => bb8;
bb8: _14 = Lt(move _15, copy _12); switchInt(move _14) -> [0: bb9, otherwise: bb26];
bb9: _18 = &mut _10; _17 = @Vec::<&Vote>::truncate(move _18, copy _12) => bb10;
bb10: _43 = no_retag copy Core.crypto; _45 = copy (_43.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _21 = &(*_45); _23 = &(*_1); _22 = Core::n(move _23) => bb11;
bb11: _25 = &_10; _24 = <@Vec<&Vote> as Deref>::deref(copy _25) => bb12;
bb12: _20 = form_qc(copy _21, move _22, copy _24) => bb13;
bb13: _27 = discriminant(_20); switchInt(move _27) -> [0: bb17, 1: bb15, otherwise: bb14];
bb14: unreachable;
bb15: _26 = discriminant(((_20 as Err).0: crypto::FormError)); switchInt(move _26) -> [4: bb16, otherwise: bb25];
bb16: _29 = copy ((((_20 as Err).0: crypto::FormError) as AggregationFailed).0: crypto::AggregationError); _33 = discriminant(Vote.kind); switchInt(move _33) -> [0: bb19, 1: bb18, otherwise: bb14];
bb17: _28 = move ((_20 as Ok).0: message::Qc); _44 = const true; _19 = move _28; _37 = &_19; _36 = Core::cache_cert_qc(copy _1, copy _37) => bb21;
bb18: _32 = CertificateKind::Commit; goto -> bb20;
bb19: _32 = CertificateKind::Prepare; goto -> bb20;
bb20: _34 = copy Vote.height; _35 = copy Vote.view; _31 = LocalFault::AggregationFailed { kind: move _32, height: move _34, view: move _35, error: copy _29 }; _30 = Core::local_fault(copy _1, move _31) => bb32;
bb21: _38 = discriminant(Qc.kind); switchInt(move _38) -> [0: bb23, 1: bb22, otherwise: bb14];
bb22: _44 = const false; _41 = move _19; _42 = Via::Formed; _0 = round::<impl Core>::commit_height(copy _1, move _41, move _42) => bb33;
bb23: _44 = const false; _39 = move _19; _40 = PqcVia::Formed; _0 = votes::<impl Core>::on_qc(copy _1, move _39, move _40) => bb34;
bb24: _44 = const false; drop(_10) => bb27;
bb25: _44 = const false; goto -> bb26;
bb26: drop(_10) => bb27;
bb27: return;
bb32: goto -> bb25;
bb33: goto -> bb24;
bb34: goto -> bb24;""",
    'restore': """()
bb0: _137 = const false; _136 = const false; _134 = const false; _135 = const false; _137 = const true; _4 = &(*_1); _5 = &_2; _3 = restart::<impl Core>::record_matches_tip(move _4, copy _5) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _10 = &(*_1); _9 = Core::signer(move _10) => bb4;
bb3: _7 = HaltReason::SafetyRecordInconsistent; _6 = Core::halt(copy _1, move _7) => bb86;
bb4: _11 = discriminant(_9); switchInt(move _11) -> [1: bb5, 0: bb69, otherwise: bb12];
bb5: _8 = copy ((_9 as Some).0: machine::Me); _15 = &SafetyRecord.lock; _14 = @Option::<Qc>::iter(move _15) => bb6;
bb6: _17 = &SafetyRecord.parent_commit_qc; _16 = @Option::<Qc>::iter(move _17) => bb7;
bb7: _13 = <std::option::Iter<'_, Qc> as Iterator>::chain::<std::option::Iter<'_, Qc>>(move _14, move _16) => bb8;
bb8: _12 = <std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as IntoIterator>::into_iter(move _13) => bb9;
bb9: _18 = move _12; goto -> bb10;
bb10: _20 = &mut _18; _19 = <std::iter::Chain<std::option::Iter<'_, Qc>, std::option::Iter<'_, Qc>> as Iterator>::next(copy _20) => bb11;
bb11: _21 = discriminant(_19); switchInt(move _21) -> [0: bb14, 1: bb13, otherwise: bb12];
bb12: unreachable;
bb13: _22 = copy ((_19 as Some).0: &message::Qc); _23 = Core::cache_cert_qc(copy _1, copy _22) => bb87;
bb14: _24 = &SafetyRecord.high_tc; _25 = discriminant((*_24)); switchInt(move _25) -> [1: bb15, 0: bb17, otherwise: bb12];
bb15: _26 = &(((*_24) as Some).0: message::TimeoutCert); _133 = no_retag copy Core.crypto; _139 = copy (_133.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _28 = &(*_139); _27 = TimeoutCert::digest(copy _26, copy _28) => bb16;
bb16: _30 = &mut Core.cert_cache; _29 = CertCache::insert(move _30, copy _27) => bb88;
bb86: goto -> bb69;
bb87: goto -> bb10;
bb88: goto -> bb17;
bb69: drop(_2) => bb70;
bb70: return;""",
    'formQcKind': """&VoteKind: _1 = VoteKind::Prepare; _0 = &_1; return;""",
    'sites': """restart.rs::blank | _ = <CertCache as Default>::default();
restart.rs::restore_round | _ = Core::cache_cert_qc(copy _, copy _);
restart.rs::restore_round | _ = &mut Core.cert_cache;
restart.rs::restore_round | _ = CertCache::insert(move _, copy _);
round.rs::enter_height | _ = &mut Core.cert_cache;
round.rs::enter_height | _ = CertCache::reset(move _, move _);
sync.rs::process_sync_buffer | _ = &Core.cert_cache;
sync.rs::process_sync_buffer | _ = CertCache::contains(move _, copy _);
timeout.rs::try_form_tc | _ = &mut Core.cert_cache;
timeout.rs::try_form_tc | _ = CertCache::insert(move _, copy _);
votes.rs::try_form_qc | _ = Core::cache_cert_qc(copy _, copy _);
mod.rs::clone | _ = CertCache { set: move _, order: move _, cap: move _ };
mod.rs::fmt | _ = const "CertCache";
mod.rs::default | _ = CertCache { set: move _, order: move _, cap: move _ };
mod.rs::insert | _ = CertCache::hit(copy _, copy _);
mod.rs::footprint | _ = &(Core.cert_cache.0: std::collections::BTreeSet<types::Hash32>);
mod.rs::verify_qc_cached | _ = &mut Core.cert_cache;
mod.rs::verify_qc_cached | _ = CertCache::hit(move _, copy _);
mod.rs::verify_qc_cached | _ = &mut Core.cert_cache;
mod.rs::verify_qc_cached | _ = CertCache::insert(move _, copy _);
mod.rs::verify_tc_cached | _ = &mut Core.cert_cache;
mod.rs::verify_tc_cached | _ = CertCache::hit(move _, copy _);
mod.rs::verify_tc_cached | _ = &Core.cert_cache;
mod.rs::verify_tc_cached | _ = &mut Core.cert_cache;
mod.rs::verify_tc_cached | _ = CertCache::insert(move _, copy _);
mod.rs::verify_tc_cached | _ = &mut Core.cert_cache;
mod.rs::verify_tc_cached | _ = CertCache::insert(move _, copy _);
mod.rs::verify_tc_cached::{closure#0} | _ = no_retag copy (_.1: &machine::CertCache);
mod.rs::verify_tc_cached::{closure#0} | _ = CertCache::contains(copy _, copy _);
mod.rs::cache_cert_qc | _ = &mut Core.cert_cache;
mod.rs::cache_cert_qc | _ = CertCache::insert(move _, copy _);""",
}


LEAN_OPS = {"Eq": "==", "Ne": "!=", "eq": "==", "ne": "!=", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def render(ops):
    o = {name: LEAN_OPS[op] for name, op in ops.items()}
    return f"""-- Generated by scripts/formal/sumeragi_cert_cache_mir.py from the pinned reducer MIR. Do not edit.

/-! # Compiled certificate cache

`CertCache` (`machine/mod.rs`) stores certificate digests. `Core::verify_qc_cached` and
`Core::verify_tc_cached` return `true` on a hit without running the aggregate verifier.
This program is the normal-return projection of the reviewed MIR of
`CertCache::{{hit, contains, insert, reset}}`, the two cached verifiers and
`Core::cache_cert_qc`, of `try_form_tc`'s insertion of a locally formed TC, and of the
insertion prefix of `restore_round` (entered only through `bb0`, after
`record_matches_tip(&record)` returned true and `signer()` returned `Some`).

Digests are opaque naturals. `BTreeSet<Hash32>` is a list read through membership,
`insert` (no duplicate), `remove` (first occurrence) and `clear`; `VecDeque<Hash32>` is a
list with `push_back`, `pop_front`, `len`, `clear`, and `iter().position` followed by
`remove` and `push_back` (`promote`). Results of other calls are observations: the
configuration lookups, `EpochConfig::contains`, `Qc::digest`, `TimeoutCert::digest`
(a function of the certificate), and the results of the opaque verifier calls
`Verifier::verify_qc`, `verify_tc` and `verify_tc_with_verified_high_qc`.

The comparisons `{o['capZero']}` (cap test), `{o['evict']}` (eviction), `{o['qcEpoch']}`
(QC epoch), `{o['tcHeight']}` (TC height) and `{o['tcEpoch']}` (TC epoch) are read from the MIR.

The reviewed inventory of every reducer statement that names `Core.cert_cache` or
`cache_cert_qc` is: the two verifiers, `cache_cert_qc` (called from `try_form_qc` on the
`form_qc` result and from `restore_round`), `try_form_tc` (insert after `form_tc`
returned `Ok`), `restore_round` (insert of the high TC digest), `enter_height` (`reset`),
`process_sync_buffer` and the `verify_tc_cached` closure (`contains`), `footprint`
(length), the derived `Clone`, `Debug`, `Default`, and `blank` (`Default`). -/
namespace Sumeragi.CompiledCertCacheProgram

/-- `CertCache {{ set, order, cap }}`. -/
structure Cache where
  set : List Nat
  order : List Nat
  cap : Nat
  deriving DecidableEq, Repr

/-- `BTreeSet::insert`. -/
def setInsert (s : List Nat) (d : Nat) : List Nat := if d ∈ s then s else d :: s

/-- `order.iter().position(|x| x == d)`, then `order.remove(i)` and `order.push_back(e)`. -/
def promote (o : List Nat) (d : Nat) : List Nat := if d ∈ o then o.erase d ++ [d] else o

/-- `CertCache::hit`: membership, and a hit becomes the most recently used entry. -/
def hit (c : Cache) (d : Nat) : Bool × Cache :=
  if d ∈ c.set then (true, {{ c with order := promote c.order d }}) else (false, c)

/-- `CertCache::contains`. -/
def contains (c : Cache) (d : Nat) : Bool := decide (d ∈ c.set)

/-- `order.pop_front()` and, on `Some(old)`, `set.remove(&old)`. -/
def evictFront (c : Cache) : Cache :=
  match c.order with
  | [] => c
  | old :: rest => {{ c with set := c.set.erase old, order := rest }}

/-- `CertCache::insert`. -/
def insert (c : Cache) (d : Nat) : Cache :=
  if c.cap {o['capZero']} 0 then c else
  match hit c d with
  | (true, c₁) => c₁
  | (false, c₁) =>
    let c₂ : Cache := {{ c₁ with set := setInsert c₁.set d, order := c₁.order ++ [d] }}
    if c₂.order.length {o['evict']} c₂.cap then evictFront c₂ else c₂

/-- `CertCache::reset(cap)`. -/
def reset (_c : Cache) (cap : Nat) : Cache := {{ set := [], order := [], cap := cap }}

/-- Observations of one `verify_qc_cached(&qc)` call. -/
structure QcCall where
  /-- `self.config(qc.height)` is `Some(active)`. -/
  active : Bool
  /-- `qc.epoch` and `active.epoch.id`. -/
  qcEpoch : Nat
  activeEpoch : Nat
  /-- `active.epoch.contains(qc.height)`. -/
  covers : Bool
  /-- `qc.digest(crypto)`. -/
  digest : Nat
  /-- The second lookup `self.config(qc.height)` (after the miss) is `Some(config)`. -/
  config : Bool
  /-- `self.verifier(config).verify_qc(qc).is_ok()`, read only on a miss with a config. -/
  verified : Bool
  deriving DecidableEq, Repr

/-- `Core::verify_qc_cached`: the result and the cache after the call. -/
def verifyQcCached (i : QcCall) (c : Cache) : Bool × Cache :=
  if !i.active then (false, c)
  else if i.qcEpoch {o['qcEpoch']} i.activeEpoch then (false, c)
  else if !i.covers then (false, c)
  else match hit c i.digest with
    | (true, c₁) => (true, c₁)
    | (false, c₁) =>
      if !i.config then (false, c₁)
      else if i.verified then (true, insert c₁ i.digest) else (false, c₁)

/-- Observations of one `verify_tc_cached(&tc)` call. -/
structure TcCall where
  awaiting : Bool
  /-- `tc.height` and `self.height`. -/
  tcHeight : UInt64
  height : UInt64
  /-- `tc.epoch` and `self.cfg.epoch.id`. -/
  tcEpoch : Nat
  cfgEpoch : Nat
  /-- `tc.digest(crypto)`. -/
  digest : Nat
  /-- `tc.high_pqc` mapped through `Qc::digest` (computed in the closure and again
  before its insert; `Qc::digest` is a function of the certificate). -/
  high : Option Nat
  /-- `verifier(&cfg).verify_tc(tc).is_ok()`. -/
  full : Bool
  /-- `verifier(&cfg).verify_tc_with_verified_high_qc(tc).is_ok()`. -/
  withHigh : Bool
  deriving DecidableEq, Repr

/-- `tc.high_pqc.as_ref().is_some_and(|qc| cert_cache.contains(&qc.digest(crypto)))`. -/
def highCached (i : TcCall) (c : Cache) : Bool := i.high.any (contains c)

/-- `Core::verify_tc_cached`: the result and the cache after the call. -/
def verifyTcCached (i : TcCall) (c : Cache) : Bool × Cache :=
  if i.awaiting then (false, c)
  else if i.tcHeight {o['tcHeight']} i.height then (false, c)
  else if i.tcEpoch {o['tcEpoch']} i.cfgEpoch then (false, c)
  else match hit c i.digest with
    | (true, c₁) => (true, c₁)
    | (false, c₁) =>
      let ok := if highCached i c₁ then i.withHigh else i.full
      if ok then
        (true, insert (match i.high with | some h => insert c₁ h | none => c₁) i.digest)
      else (false, c₁)

/-- `Core::cache_cert_qc(&qc)` for a QC with digest `d`. -/
def cacheCertQc (c : Cache) (d : Nat) : Cache := insert c d

/-- Observations of one `try_form_tc(view)` call up to its insertion. -/
structure FormTcCall where
  /-- `self.high_tc.as_ref().is_none_or(|tc| tc.view < view)`. -/
  fresh : Bool
  /-- `same.len() >= self.cfg.committee.q()`. -/
  enough : Bool
  /-- `form_tc(crypto, n, &same)` returned `Ok(tc)`, with `tc.digest(crypto)`. -/
  formed : Option Nat
  deriving DecidableEq, Repr

/-- The cache after `try_form_tc`'s insertion (before `on_verified_tc`). -/
def formTcCache (i : FormTcCall) (c : Cache) : Cache :=
  if !i.fresh then c else if !i.enough then c else
  match i.formed with
  | some d => insert c d
  | none => c

/-- Observations of `restore_round(record)` up to its last cache insertion. -/
structure RestoreCall where
  /-- `self.record_matches_tip(&record)`. -/
  tipMatches : Bool
  /-- `self.signer()` is `Some`. -/
  signer : Bool
  /-- Digests of `record.lock`, `record.parent_commit_qc` and `record.high_tc`. -/
  lock : Option Nat
  parent : Option Nat
  highTc : Option Nat
  deriving DecidableEq, Repr

/-- `for qc in record.lock.iter().chain(record.parent_commit_qc.iter()) {{ cache_cert_qc(qc) }}`,
then the high TC digest. -/
def restoreCache (r : RestoreCall) (c : Cache) : Cache :=
  if !r.tipMatches then c else if !r.signer then c else
  let c₁ := (r.lock.toList ++ r.parent.toList).foldl cacheCertQc c
  match r.highTc with
  | some d => insert c₁ d
  | none => c₁

/-- One cache operation of the reducer between two `reset`s. `lookup` is a read
(`process_sync_buffer`, the `verify_tc_cached` closure). -/
inductive Op where
  | qc (i : QcCall)
  | tc (i : TcCall)
  | formedQc (digest : Nat)
  | formedTc (i : FormTcCall)
  | restore (r : RestoreCall)
  | lookup (digest : Nat)
  deriving DecidableEq, Repr

def Op.apply : Op → Cache → Cache
  | .qc i, c => (verifyQcCached i c).2
  | .tc i, c => (verifyTcCached i c).2
  | .formedQc d, c => cacheCertQc c d
  | .formedTc i, c => formTcCache i c
  | .restore r, c => restoreCache r c
  | .lookup _, c => c

def run (c : Cache) (ops : List Op) : Cache := ops.foldl (fun c o => o.apply c) c

end Sumeragi.CompiledCertCacheProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    check_templates(actual, CACHE_EXPECTED, "certificate cache")
    return render(ops)


def main(argv=None):
    return cli(__doc__, generate, OUTPUT, "compiled certificate cache matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
