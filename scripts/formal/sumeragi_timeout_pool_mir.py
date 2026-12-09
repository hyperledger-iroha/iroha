#!/usr/bin/env python3
"""Compile the reducer's timeout pool writers (`Core.timeouts`) from the pinned rustc MIR.

A locally formed TC (`try_form_tc`) is built from the timeouts pooled in
`Core.timeouts`; `form_tc` checks neither the carried QC nor `hq <= view`, so the
soundness of a formed TC rests on what the writers of the pool admit. This
translator checks, against the retained or freshly compiled reducer MIR:

* the **writer inventory**: every statement of every reducer function that
  assigns, drops or mutably borrows `Core.timeouts` or `Core.height`, or
  builds a `Core` aggregate (a balanced place parser, which also reports
  whole-`Core` writes and loans as `Core.*`). It must be exactly
  `Core::blank` (`construct Core`, with `timeouts: vec![None; n]` pinned),
  `enter_height` (write both: the reset `vec![None; n]` and the new height)
  and `timeout_insert` (mutable loan of the pool); no raw mutable pointer and
  no unknown instruction form may occur anywhere;
* the **callers of `timeout_insert`**: exactly `sign_timeout` (the value
  `build_timeout` returned), `on_timeout` (its argument `t`) and
  `restore_round` (the `build_timeout` of the record's `RecordedTimeout`,
  filtered by `same_height(h0)`);
* the complete normal blocks of `timeout_insert` and its four closures,
  `Core::timeout_slot` and `usize_of` (own reviewed templates); the
  replacement rule `old.view <= view` is read from the MIR;
* `on_timeout` and its two closures, `on_verified_tc`, `on_tc`,
  `check_justify` and the `on_qc`/`on_verified_tc` call inventory against
  the reviewed templates of `sumeragi_learn_mir.py` (reused, not copied); the
  height guard, the stale test (`o.view > t.view`, `o.view == t.view`) and the
  equivocation test (`o.view == t.view`) are read from the MIR;
* `sign_timeout` and `build_timeout` through `sumeragi_signing_mir`'s checked
  tiles (reused), and `try_form_tc`, `verify_timeout_signature` and the
  verifier programs through `sumeragi_form_tc_mir.py`'s templates (reused);
* the `restore_round` insertion: the blocks that clone `record.timeout`,
  map it through the closure that calls `build_timeout(self, me, t.view,
  t.high_pqc)`, filter it by `same_height(h0)` and pass the payload to
  `timeout_insert`, with every use of the intermediate locals pinned;
* the `enter_height` reset blocks (`from_elem(None, cfg.committee.n())`,
  then `drop` and assignment of `Core.timeouts`).

A raw-operand check pins which value each deciding comparison reads where the
normalized text alone would not (the old or the new timeout's view, the
parameter `t` being inserted).

Generated: `formal/lean/Sumeragi/CompiledTimeoutPoolProgram.lean`, the
normal-return projection of the pool write (`timeoutInsert`), the fresh pool
and the gate of `on_timeout` up to `timeout_insert(t)` (`onTimeoutInserts`).
Results of calls are observations: `verify_qc_cached`, `same_height`, the lock
`Core.high_pqc` read at the carried-QC test. `verify_timeout_signature` is the
compiled `CompiledFormTcProgram.verifyTimeoutSignature`. Trusted: `usize_of`
(`usize::try_from(u32).unwrap_or(usize::MAX)`) is the identity on the
supported targets, `<[T]>::get`/`get_mut` are list lookup, `from_elem` is
`List.replicate`, and derived `PartialEq` on `Qc` is equality of the modelled
fields. Debug-scope and storage markers are skipped; cleanup blocks and unwind
edges are not interpreted.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_form_tc_mir as form_tc  # noqa: E402
import sumeragi_learn_mir as learn  # noqa: E402
import sumeragi_signing_mir as signing  # noqa: E402
from sumeragi_cert_cache_mir import Unsupported  # noqa: E402,F401

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledTimeoutPoolProgram.lean"
MACHINE = common.MACHINE


def require(test, detail):
    if not test:
        raise Unsupported(f"timeout pool MIR: {detail}")


# ---------------------------------------------------------------------------
# Layouts

LAYOUTS = {
    "TimeoutVote": {"instance": 0, "epoch": 1, "height": 2, "view": 3, "high_pqc": 4, "signer": 5, "sig": 6,
                    "load": 7},
    "RecordedTimeout": {"view": 0, "high_pqc": 1, "load": 2},
}
CORE_FIELDS = {"height": 20, "cfg": 22, "high_pqc": 56, "timeouts": 55}
SAFETY_FIELDS = {"timeout": 9}


def _layouts(mir):
    for typ, expected in LAYOUTS.items():
        require(reader.fields(mir, typ) == expected, f"changed {typ} field layout")
    core = reader.fields(mir, "Core")
    for field, index in CORE_FIELDS.items():
        require(core.get(field) == index, f"changed Core.{field}")
    record = reader.fields(mir, "SafetyRecord")
    for field, index in SAFETY_FIELDS.items():
        require(record.get(field) == index, f"changed SafetyRecord.{field}")


# ---------------------------------------------------------------------------
# Writer inventory of `Core.timeouts` and `Core.height`

TRACKED = {"timeouts", "height"}
_INSTRUCTION = re.compile(r"(?:return|resume|unreachable|ConstEvalCounter|goto -> bb\d+|"
                          r"(?:StorageLive|StorageDead)\(_\d+\)|(?:switchInt|assert)\(.+\) -> .+);")


def _short(name):
    m = re.fullmatch(r"[\w:]*<impl at crates/iroha_sumeragi/src/[^>]+>::(.+)", name)
    return m[1] if m else name


def _top_level(inner, pattern):
    """Matches of `pattern` in `inner` outside any parentheses or angle brackets."""
    depth, spans = 0, []
    for i, ch in enumerate(inner):
        if ch in "(<[":
            depth += 1
        elif ch in ")>]":
            depth -= 1
        elif depth == 0 and (m := re.compile(pattern).match(inner, i)):
            spans.append(m)
    return spans


def _place(place, locals_, layouts):
    """Type a MIR place from the base out, with the tracked fields it lies in.

    Balanced-parenthesis parser for `_n`, `(*p)`, `(p.i: T)`, `(p as V)` and `p[_n]`;
    anything else fails closed."""
    if re.fullmatch(r"_\d+", place):
        require(place in locals_, f"undeclared local {place}")
        return locals_[place], set()
    if m := re.fullmatch(r"(.+)\[_\d+\]", place):
        _, effects = _place(m[1], locals_, layouts)
        return "", effects
    require(place.startswith("(") and place.endswith(")"), f"unrecognized place {place}")
    inner = place[1:-1]
    if inner.startswith("*"):
        typ, effects = _place(inner[1:], locals_, layouts)
        typ = re.sub(r"^(?:&(?:mut )?|\*(?:mut|const) )", "", typ, count=1)
        return typ, effects | ({typ + ".*"} if typ in layouts else set())
    if fields := _top_level(inner, r"\.(\d+): "):
        m = fields[-1]
        owner, effects = _place(inner[:m.start()], locals_, layouts)
        effects = effects - {owner + ".*"}
        if (field := layouts.get(owner, {}).get(int(m[1]))) is not None:
            effects = effects | {owner + "." + field}
        return signing._writer_type(inner[m.end():]), effects
    if casts := _top_level(inner, r" as (\w+)$"):
        m = casts[-1]
        _, effects = _place(inner[:m.start()], locals_, layouts)
        return m[1], effects
    raise Unsupported(f"timeout pool MIR: unrecognized place {place}")


def writers(mir):
    """Every function that assigns, drops, mutably borrows or constructs a tracked `Core` field.

    Whole-`Core` writes and loans (`(*_1) = …`, `&mut (*_1)`) are reported as `Core.*` and are
    not in the reviewed template, so they fail closed; a `Core { … }` aggregate is
    `construct Core`. Direct sites only: a callee holding `&mut Core` is scanned as its own
    function. Raw mutable pointers and unknown instruction forms fail closed."""
    layout = reader.fields(mir, "Core")
    layouts = {"Core": {i: f for f, i in layout.items() if f in TRACKED}}
    found = {}
    lines = iter(mir.splitlines())
    for header in lines:
        if not header.startswith("fn "):
            continue
        fn = re.fullmatch(r"fn (.+?)\(((?:_\d+: .*?)?)\) -> (.+) \{", header)
        require(fn, f"function header {header[:80]}")
        locals_ = {"_0": signing._writer_type(fn[3])}
        for m in re.finditer(r"(?:^|, )(_\d+): (.*?)(?=, _\d+: |$)", fn[2]):
            locals_[m[1]] = signing._writer_type(m[2])
        in_block = False
        effects = set()
        for line in lines:
            if line == "}":
                break
            if m := re.fullmatch(r" +let (?:mut )?(_\d+): (.+);", line):
                locals_[m[1]] = signing._writer_type(m[2])
                continue
            if re.fullmatch(r"    bb\d+(?: \(cleanup\))?: \{", line):
                in_block = True
                continue
            if line == "    }":
                in_block = False
            if not in_block:
                continue
            st = line.strip()
            require(not re.search(r"\bas \*mut\b|&raw mut ", st), f"raw mutable pointer in {_short(fn[1])}")
            if dropped := re.fullmatch(r"drop\((.+)\) -> .+;", st):
                _, touched = _place(dropped[1], locals_, layouts)
                effects.update("write " + f for f in touched)
                continue
            if " = " not in st:
                require(_INSTRUCTION.fullmatch(st), f"unknown instruction in {_short(fn[1])}: {st}")
                continue
            dst, rhs = st.removesuffix(";").split(" = ", 1)
            rhs = rhs.split(" -> ", 1)[0]
            if not re.fullmatch(r"_\d+", dst):
                _, touched = _place(dst, locals_, layouts)
                effects.update("write " + f for f in touched)
            if borrow := re.fullmatch(r"&(?:raw )?mut (.+)", rhs):
                _, loaned = _place(borrow[1], locals_, layouts)
                effects.update("loan " + f for f in loaned)
            if re.match(r"(?:machine::)?Core \{", rhs):
                effects.add("construct Core")
        else:
            raise Unsupported(f"timeout pool MIR: unterminated {header[:80]}")
        if effects:
            short = _short(fn[1])
            require(short not in found, f"duplicate writer {short}")
            found[short] = effects
    return found


def insert_callers(mir):
    """Every call of `timeout_insert`, with its argument. Any other mention (a function
    pointer, a call on an unwind path) fails closed."""
    out = []
    for full, ps, ret, body in common.functions(mir):
        if "timeout_insert" not in body:
            continue
        own = re.fullmatch(r".*::timeout_insert(?:::\{closure#\d+\})?", full)
        raw_calls = 0
        for line in body.splitlines():
            st = line.strip()
            if "timeout_insert" not in st or st.startswith(("debug ", "let ", "scope ")):
                continue
            call = re.fullmatch(r"_\d+ = timeout::<impl Core>::timeout_insert\(.+", st)
            require(call or (own and "{closure timeout_insert::{closure#" in st),
                    f"unclassified mention of timeout_insert in {_short(full)}: {st}")
            raw_calls += bool(call)
        _, normal, _ = common.parse(ps, body, full)
        normal_calls = sum("::timeout_insert(" in row for rows in normal.values() for row in rows)
        require(raw_calls == normal_calls, f"timeout_insert call outside the normal blocks of {_short(full)}")
        for label, rows in normal.items():
            for row in rows:
                if "::timeout_insert(" not in row:
                    continue
                m = re.fullmatch(r"_\d+ = timeout::<impl Core>::timeout_insert\(copy _1, ((?:copy|move) _\d+)\)"
                                 r" -> \[return: bb\d+, unwind(?: continue|: bb\d+)\];", row)
                require(m, f"unclassified timeout_insert call in {_short(full)}: {row}")
                out.append(f"{_short(full)} {label} | {m[1]}")
    return sorted(out)


INSERT_CALLERS = [
    "on_timeout bb27 | move _59",
    "restore_round bb60 | copy _123",
    "sign_timeout bb36 | move _70",
]


# ---------------------------------------------------------------------------
# Programs

OWN_PROGRAMS = {
    "timeoutInsert": ("timeout.rs", "timeout_insert", "_1: &mut Core, _2: TimeoutVote"),
    "insertNewer": ("timeout.rs", "timeout_insert::{closure#0}", None),
    "insertView": ("timeout.rs", "timeout_insert::{closure#1}", None),
    "insertOrder": ("timeout.rs", "timeout_insert::{closure#2}", None),
    "insertBelow": ("timeout.rs", "timeout_insert::{closure#3}", None),
    "timeoutSlot": ("mod.rs", "timeout_slot", "_1: &Core, _2: u32"),
    "restoreBuild": ("restart.rs", "restore_round::{closure#2}", None),
    "restoreSame": ("restart.rs", "restore_round::{closure#7}", None),
}
FREE_PROGRAMS = {"usizeOf": ("usize_of", "_1: u32")}
RESTORE = ("restart.rs", "restore_round", "_1: &mut Core, _2: SafetyRecord")
RESTORE_BLOCKS = ("bb5", "bb36", "bb37", "bb58", "bb59", "bb60")
# Every use of the locals carrying the restored timeout, by block.
RESTORE_LOCALS = {
    "_8": ("bb5", "bb37", "bb44"),
    "_65": ("bb37", "bb42", "bb58"),
    "_66": ("bb36", "bb37"),
    "_117": ("bb58", "bb59", "bb60"),
    "_118": ("bb58",),
    "_123": ("bb60",),
}
ENTER = ("round.rs", "enter_height", "_1: &mut Core, _2: u64, _3: bool")
ENTER_BLOCKS = ("bb33", "bb35", "bb36", "bb37")
# `Core::blank` (the only `Core { … }` aggregate): `timeouts: vec![None; cfg.committee.n()]`.
BLANK = ("restart.rs", "blank", None)
BLANK_BLOCKS = ("bb22", "bb37")
# `n` also sizes the empty load attestation (`load: (tip.height, Bitmap::new(n))`, bb45); the
# aggregate follows in bb46.
BLANK_LOCALS = {"_49": ("bb22", "bb36", "bb37", "bb45"), "_84": ("bb31", "bb46"), "_112": ("bb37", "bb46"),
                "_113": ("bb37",)}
BLANK_FIELDS = ("timeouts: move _112", "cfg: move _84")
# Programs whose reviewed templates are `sumeragi_learn_mir.LEARN_EXPECTED`'s.
LEARN_REUSED = ("onTimeout", "staleTimeout", "sameView", "onVerifiedTc", "newerTc", "onTc", "staleTc",
                "checkJustify", "justifyVerify", "calls")

OPERATORS = {
    # name: (program, pattern with one group, allowed operators)
    "replaces": ("insertNewer", r"_0 = (Le|Lt|Ge|Gt)\(move _3, move _4\)", ("Le", "Lt", "Ge", "Gt")),
    "staleAbove": ("staleTimeout", r"_3 = (Gt|Ge|Lt|Le)\(move _4, move _5\)", ("Gt", "Ge", "Lt", "Le")),
    "staleSame": ("staleTimeout", r"_6 = (Eq|Ne)\(move _7, move _8\)", ("Eq", "Ne")),
    "equivocation": ("sameView", r"_0 = (Eq|Ne)\(move _3, move _4\)", ("Eq", "Ne")),
}

# Raw (un-normalized) rows that fix which value a comparison or a call reads.
RAW_ROWS = {
    ("timeout.rs", "on_timeout::{closure#0}", None): {
        "bb0": ("_4 = copy ((*_2).3: u64);", "_17 = no_retag copy (_1.0: &message::TimeoutVote);",
                "_5 = copy ((*_17).3: u64);"),
        "bb2": ("_7 = copy ((*_2).3: u64);", "_18 = no_retag copy (_1.0: &message::TimeoutVote);",
                "_8 = copy ((*_18).3: u64);"),
        "bb7": ("_15 = &((*_2).7: types::Bitmap);", "_20 = no_retag copy (_1.0: &message::TimeoutVote);",
                "_16 = &((*_20).7: types::Bitmap);"),
    },
    ("timeout.rs", "on_timeout::{closure#1}", None): {
        "bb0": ("_3 = copy ((*_2).3: u64);", "_5 = no_retag copy (_1.0: &u64);", "_4 = copy (*_5);"),
    },
    ("timeout.rs", "timeout_insert::{closure#0}", None): {
        "bb0": ("_3 = copy ((*_2).3: u64);", "_5 = no_retag copy (_1.0: &u64);", "_4 = copy (*_5);"),
    },
    ("timeout.rs", "on_timeout", "_1: &mut Core, _2: TimeoutVote"): {
        "bb0": ("_4 = copy (_2.2: u64);", "_5 = copy ((*_1).20: u64);"),
        "bb1": ("_10 = copy (_2.5: u32);",),
        "bb17": ("_38 = &(_2.3: u64);",),
        "bb27": ("_59 = move _2;",),
    },
    ("timeout.rs", "timeout_insert", "_1: &mut Core, _2: TimeoutVote"): {
        "bb0": ("_3 = copy (_2.3: u64);",),
        "bb1": ("_8 = copy (_2.5: u32);",),
        "bb7": ("_18 = move _2;",),
    },
    ("restart.rs", "restore_round", "_1: &mut Core, _2: SafetyRecord"): {
        "bb36": ("_67 = &(_2.9: std::option::Option<safety::RecordedTimeout>);",),
    },
    ("restart.rs", "blank", None): {
        "bb22": ("_50 = &(_7.1: types::Committee);",),
        "bb31": ("_84 = move _7;",),
    },
    ("restart.rs", "restore_round::{closure#2}", None): {
        "bb0": ("_4 = copy (_2.0: u64);", "_5 = move (_2.1: std::option::Option<message::Qc>);",
                "_6 = move (_2.2: types::Bitmap);"),
    },
    # `on_verified_tc(tc, _)` hands `tc.high_pqc` to `on_qc` and computes from `tc.view`.
    ("timeout.rs", "on_verified_tc", "_1: &mut Core, _2: TimeoutCert, _3: bool"): {
        "bb7": ("_13 = &(_2.6: std::option::Option<message::Qc>);",),
        "bb10": ("_20 = copy (_2.3: u64);",),
        "bb12": ("_23 = copy (_2.3: u64);",),
    },
}
# Parameters never assigned or mutably borrowed in these functions (normal and cleanup blocks).
UNWRITTEN = {
    ("timeout.rs", "on_verified_tc", "_1: &mut Core, _2: TimeoutCert, _3: bool"): "_2",
    ("timeout.rs", "on_timeout", "_1: &mut Core, _2: TimeoutVote"): "_2",
    ("timeout.rs", "timeout_insert", "_1: &mut Core, _2: TimeoutVote"): "_2",
}


def _unwritten(mir):
    for (path, name, params), local in UNWRITTEN.items():
        full, ps, ret, body = common.find(mir, MACHINE + path, name, params)
        pattern = rf"&(?:raw )?mut \(?{local}\b|^\s*\(?{local}(?:\.\d+: [^)]*\))? = |&(?:raw )?mut \({local}\."
        require(not re.search(pattern, body, re.M), f"{name}: parameter {local} written")


def _raw_rows(mir):
    for (path, name, params), blocks in RAW_ROWS.items():
        full, ps, ret, body = common.find(mir, MACHINE + path, name, params)
        _, normal, _ = common.parse(ps, body, name)
        for label, rows in blocks.items():
            require(label in normal, f"{name}: missing {label}")
            for row in rows:
                require(row in normal[label], f"{name} {label}: missing {row}")


def _rows(text):
    return dict(line.split(": ", 1) for line in text.splitlines()[1:])


def _pinned(mir, spec, labels, local_uses=None, written_ok=False):
    """The listed normal blocks of a large function, and every use of the listed locals."""
    path, name, params = spec
    text = common.program(mir, MACHINE + path, name, params)
    rows = _rows(text)
    require(set(labels) <= rows.keys(), f"{name}: missing blocks {sorted(set(labels) - rows.keys())}")
    for local, where in (local_uses or {}).items():
        used = {label for label, row in rows.items() if re.search(re.escape(local) + r"\b", row)}
        require(used == set(where), f"{name}: uses of {local} in {sorted(used)}")
    require(written_ok or not re.search(r"&mut _2\b|(?:^|; )_2 = ", "\n".join(rows.values())),
            f"{name}: parameter _2 written")
    return "\n".join(f"{label}: {rows[label]}" for label in labels)


def programs(mir):
    _layouts(mir)
    out = {}
    for alias, (path, name, params) in OWN_PROGRAMS.items():
        out[alias] = common.program(mir, MACHINE + path, name, params)
    for alias, (name, params) in FREE_PROGRAMS.items():
        full, ps, ret, body = common.find_free(mir, name, params)
        out[alias] = common.normalize(mir, ps, ret, body, name)
    out["restoreInsert"] = _pinned(mir, RESTORE, RESTORE_BLOCKS, RESTORE_LOCALS)
    out["enterReset"] = _pinned(mir, ENTER, ENTER_BLOCKS)
    blank = _pinned(mir, BLANK, BLANK_BLOCKS, BLANK_LOCALS, written_ok=True)
    aggregate = [row for row in _rows(common.program(mir, MACHINE + BLANK[0], BLANK[1])).values()
                 if " = Core { " in row]
    require(len(aggregate) == 1, "Core::blank aggregate")
    for field in BLANK_FIELDS:
        name = field.split(":", 1)[0]
        require(aggregate[0].count(field) == 1 and len(re.findall(rf"[{{,] {name}: ", aggregate[0])) == 1,
                f"Core::blank field {name}")
    out["blankPool"] = blank + "\nfields: " + ", ".join(BLANK_FIELDS)
    return out


def extracted(mir):
    """Own and reused programs with each deciding comparison replaced by its `@name`."""
    actual = programs(mir)
    learned, learn_ops = learn.extracted(mir)
    for key in LEARN_REUSED:
        actual[key] = learned[key]
    ops = {"timeoutHeight": learn_ops["timeoutHeight"]}
    reused = {key: learn.LEARN_EXPECTED[key] for key in LEARN_REUSED}
    for name, (owner, pattern, choices) in OPERATORS.items():
        actual[owner], ops[name] = common.extract(actual[owner], pattern, name, choices)
        if owner in reused:
            reused[owner], _ = common.extract(reused[owner], pattern, name, choices)
    for key, text in reused.items():
        require(actual[key] == text, f"unreviewed {key} MIR (template of sumeragi_learn_mir.py)")
        del actual[key]
    actual["writers"] = "\n".join(f"{k} | {', '.join(sorted(v))}" for k, v in sorted(writers(mir).items()))
    actual["callers"] = "\n".join(insert_callers(mir))
    _raw_rows(mir)
    _unwritten(mir)
    # Reused checks: `sign_timeout`/`build_timeout` tiles, and the formation/verifier templates.
    signing._ct_checked(mir)
    formed, _ = form_tc.extracted(mir)
    common.check_templates(formed, form_tc.EXPECTED, "form_tc")
    return actual, ops


# Reviewed normal blocks. `@name` marks a comparison read from the MIR (OPERATORS).
EXPECTED = {
    'timeoutInsert': """()
bb0: _48 = const false; _48 = const true; _3 = copy TimeoutVote.view; _6 = &mut Core.timeouts; _5 = <@Vec<@Option<TimeoutVote>> as DerefMut>::deref_mut(move _6) => bb1;
bb1: _8 = copy TimeoutVote.signer; _7 = usize_of(move _8) => bb2;
bb2: _4 = core::slice::<impl [@Option<TimeoutVote>]>::get_mut::<usize>(copy _5, move _7) => bb3;
bb3: _9 = discriminant(_4); switchInt(move _9) -> [1: bb4, 0: bb28, otherwise: bb35];
bb4: _11 = &((_4 as Some).0: &mut @Option<message::TimeoutVote>); _46 = no_retag copy (*_11); _14 = &(*_46); _13 = @Option::<TimeoutVote>::as_ref(move _14) => bb5;
bb5: _16 = &_3; _15 = {closure timeout_insert::{closure#0}} { view: move _16 }; _12 = @Option::<&TimeoutVote>::is_none_or::<{closure timeout_insert::{closure#0}}>(move _13, move _15) => bb6;
bb6: switchInt(move _12) -> [0: bb28, otherwise: bb7];
bb7: _10 = move ((_4 as Some).0: &mut @Option<message::TimeoutVote>); _48 = const false; _18 = move _2; _17 = @Option::<TimeoutVote>::Some(move _18); drop((*_10)) => bb8;
bb8: (*_10) = move _17; _19 = copy Core.height; _20 = timeout::<impl Core>::try_form_tc(copy _1, copy _3) => bb10;
bb10: _22 = &(*_1); _21 = Core::same_height(move _22, copy _19) => bb11;
bb11: switchInt(move _21) -> [0: bb28, otherwise: bb12];
bb12: _28 = &Core.timeouts; _27 = <@Vec<@Option<TimeoutVote>> as Deref>::deref(move _28) => bb13;
bb13: _26 = core::slice::<impl [@Option<TimeoutVote>]>::iter(copy _27) => bb14;
bb14: _25 = <std::slice::Iter<'_, @Option<TimeoutVote>> as Iterator>::flatten(move _26) => bb15;
bb15: _24 = <Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>> as Iterator>::map::<u64, {closure timeout_insert::{closure#1}}>(move _25, const ZeroSized: {closure timeout_insert::{closure#1}}) => bb16;
bb16: _23 = <std::iter::Map<Flatten<std::slice::Iter<'_, @Option<TimeoutVote>>>, {closure timeout_insert::{closure#1}}> as Iterator>::collect::<@Vec<u64>>(move _24) => bb17;
bb17: _31 = &mut _23; _30 = <@Vec<u64> as DerefMut>::deref_mut(move _31) => bb18;
bb18: _29 = core::slice::<impl [u64]>::sort_unstable_by::<{closure timeout_insert::{closure#2}}>(copy _30, const ZeroSized: {closure timeout_insert::{closure#2}}) => bb19;
bb19: _34 = &_23; _33 = <@Vec<u64> as Deref>::deref(move _34) => bb20;
bb20: _36 = &(Core.cfg.1: types::Committee); _35 = Committee::f(move _36) => bb21;
bb21: _32 = core::slice::<impl [u64]>::get::<usize>(copy _33, move _35) => bb22;
bb22: _37 = discriminant(_32); switchInt(move _37) -> [1: bb23, 0: bb27, otherwise: bb35];
bb23: _47 = no_retag copy ((_32 as Some).0: &u64); _38 = copy (*_47); _40 = copy Core.view; _39 = Ge(copy _38, move _40); switchInt(move _39) -> [0: bb27, otherwise: bb24];
bb24: _42 = copy Core.timeout_view; _44 = &_38; _43 = {closure timeout_insert::{closure#3}} { w_star: move _44 }; _41 = @Option::<u64>::is_none_or::<{closure timeout_insert::{closure#3}}>(move _42, move _43) => bb25;
bb25: switchInt(move _41) -> [0: bb27, otherwise: bb26];
bb26: _45 = timeout::<impl Core>::sign_timeout(copy _1, copy _38) => bb36;
bb27: drop(_23) => bb29;
bb28: switchInt(copy _48) -> [0: bb29, otherwise: bb32];
bb29: return;
bb32: drop(_2) => bb29;
bb35: unreachable;
bb36: goto -> bb27;""",
    'insertNewer': """bool
bb0: _3 = copy TimeoutVote.view; _5 = no_retag copy (_1.0: &u64); _4 = copy (*_5); _0 = @replaces(move _3, move _4); return;""",
    'insertView': """u64
bb0: _0 = copy TimeoutVote.view; return;""",
    'insertOrder': """std::cmp::Ordering
bb0: _0 = <u64 as Ord>::cmp(copy _3, copy _2) => bb1;
bb1: return;""",
    'insertBelow': """bool
bb0: _4 = no_retag copy (_1.0: &u64); _3 = copy (*_4); _0 = Lt(copy _2, move _3); return;""",
    'timeoutSlot': """@Option<&@Option<TimeoutVote>>
bb0: _4 = &Core.timeouts; _3 = <@Vec<@Option<TimeoutVote>> as Deref>::deref(move _4) => bb1;
bb1: _5 = usize_of(copy _2) => bb2;
bb2: _0 = core::slice::<impl [@Option<TimeoutVote>]>::get::<usize>(copy _3, move _5) => bb3;
bb3: return;""",
    'restoreBuild': """@Option<TimeoutVote>
bb0: _7 = no_retag copy (_1.0: &mut machine::Core); _8 = no_retag copy (_1.1: &machine::Me); _3 = copy (*_8); _4 = copy (_2.0: u64); _5 = move (_2.1: @Option<message::Qc>); _6 = move (_2.2: types::Bitmap); _0 = timeout::<impl Core>::build_timeout(copy _7, move _3, move _4, move _5, move _6) => bb1;
bb1: return;""",
    'restoreSame': """bool
bb0: _4 = no_retag copy (_1.0: &machine::Core); _5 = no_retag copy (_1.1: &u64); _3 = copy (*_5); _0 = Core::same_height(copy _4, move _3) => bb1;
bb1: return;""",
    'usizeOf': """usize
bb0: _2 = <usize as TryFrom<u32>>::try_from(copy _1) => bb1;
bb1: _0 = std::result::Result::<usize, TryFromIntError>::unwrap_or(move _2, const core::num::<impl usize>::MAX) => bb2;
bb2: return;""",
    'restoreInsert': """bb5: _8 = copy ((_9 as Some).0: machine::Me); _15 = &SafetyRecord.lock; _14 = @Option::<Qc>::iter(move _15) => bb6;
bb36: _67 = &SafetyRecord.timeout; _66 = <@Option<RecordedTimeout> as Clone>::clone(move _67) => bb37;
bb37: _69 = &_8; _68 = {closure restore_round::{closure#2}} { self: copy _1, me: move _69 }; _65 = @Option::<RecordedTimeout>::and_then::<TimeoutVote, {closure restore_round::{closure#2}}>(move _66, move _68) => bb38;
bb58: _130 = const false; _118 = move _65; _120 = &(*_1); _121 = &_99; _119 = {closure restore_round::{closure#7}} { self: move _120, h0: move _121 }; _117 = @Option::<TimeoutVote>::filter::<{closure restore_round::{closure#7}}>(move _118, move _119) => bb59;
bb59: _122 = discriminant(_117); switchInt(move _122) -> [1: bb60, 0: bb61, otherwise: bb12];
bb60: _123 = move ((_117 as Some).0: message::TimeoutVote); _124 = timeout::<impl Core>::timeout_insert(copy _1, copy _123) => bb83;""",
    'enterReset': """bb33: Core.votes = move _54; _103 = const true; _58 = @Option::<TimeoutVote>::None; _60 = &HeightConfig.committee; _59 = Committee::n(move _60) => bb35;
bb35: _103 = const false; _57 = std::vec::from_elem::<@Option<TimeoutVote>>(move _58, move _59) => bb36;
bb36: _103 = const false; drop(Core.timeouts) => bb37;
bb37: Core.timeouts = move _57; _61 = @Option::<Qc>::None; drop(Core.high_pqc) => bb39;""",
    'blankPool': """bb22: _50 = &HeightConfig.committee; _49 = Committee::n(move _50) => bb23;
bb37: _113 = @Option::<TimeoutVote>::None; _112 = std::vec::from_elem::<@Option<TimeoutVote>>(move _113, copy _49) => bb38;
fields: timeouts: move _112, cfg: move _84""",
    'writers': """blank | construct Core
enter_height | write Core.height, write Core.timeouts
timeout_insert | loan Core.timeouts""",
    'callers': "\n".join(INSERT_CALLERS),
}

LEAN_OPS = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}


def render(ops):
    o = {name: LEAN_OPS[op] for name, op in ops.items()}
    return f"""-- Generated by scripts/formal/sumeragi_timeout_pool_mir.py from the pinned reducer MIR. Do not edit.
import Sumeragi.CompiledFormTcProgram

/-! # Compiled timeout pool writers

The normal-return projection of the reviewed MIR of `Core::timeout_insert` with its four
closures, `Core::timeout_slot`, `usize_of`, and `Core::on_timeout` with its two closures up to
its call `timeout_insert(t)` (`crates/iroha_sumeragi/src/machine/timeout.rs`, `mod.rs`).

Writer inventory (every reducer function that assigns, drops, mutably borrows or constructs
`Core.timeouts` or `Core.height`, checked over the whole MIR): `Core::blank` (the only `Core`
aggregate: `timeouts: vec![None; cfg.committee.n()]`, `freshPool`), `enter_height` (writes
both: the same reset and the new height) and `timeout_insert` (mutable loan of the pool:
`timeoutInsert`). So the height is constant between two fresh pools. `timeout_insert` is
called exactly by `on_timeout` (its argument `t`, after `onTimeoutInserts`), `sign_timeout`
(the vote `build_timeout(me, w, carried, load)` returned) and `restore_round` (the vote
`build_timeout(me, r.view, r.high_pqc, r.load)` for the record's `RecordedTimeout` `r`, when
`same_height(h0)`). After its write, `timeout_insert` only reads the pool (`try_form_tc`, the
`f`-th highest view) or calls `sign_timeout`, whose insertion is a separate write.

* `<[T]>::get`/`get_mut` are `List.get?`; `usize_of` is the identity on the supported targets.
* Results of calls are observations: `same_height`, `verify_qc_cached`, and `Core.high_pqc`
  read at the carried-QC test. `verify_timeout_signature` is the compiled
  `CompiledFormTcProgram.verifyTimeoutSignature`; derived `PartialEq` on `Qc` is equality.

Read from the MIR: the replacement rule `old.view {o['replaces']} view`, the height guard
`t.height {o['timeoutHeight']} height`, the stale test `o.view {o['staleAbove']} t.view` or
(`o.view {o['staleSame']} t.view`, equal `hq` and equal `load`: a timeout differing only in its
signed load is not a duplicate, §6.7), and the equivocation test
`o.view {o['equivocation']} t.view`. -/
namespace Sumeragi.CompiledTimeoutPoolProgram

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledFormTcProgram

/-- `Core.timeouts`: one slot per committee member. -/
abbrev Pool := List (Option TimeoutVote)

/-- `vec![None; cfg.committee.n()]` (`enter_height` and `Core::blank`). -/
def freshPool (n : Nat) : Pool := List.replicate n none

/-- `timeout_slot(signer)`: `timeouts.get(usize_of(signer))`. -/
def timeoutSlot (pool : Pool) (signer : Nat) : Option (Option TimeoutVote) := pool[signer]?

/-- `slot.as_ref().is_none_or(|old| old.view <= view)`: the replacement rule per signer. -/
def replaces (old : Option TimeoutVote) (view : UInt64) : Bool :=
  old.all (fun o => decide (o.view {o['replaces']} view))

/-- `timeout_insert(t)`: the pool after its write. A signer index outside the pool or a slot
holding a newer timeout leaves the pool unchanged. -/
def timeoutInsert (pool : Pool) (t : TimeoutVote) : Pool :=
  match pool[t.signer]? with
  | some old => if replaces old t.view then pool.set t.signer (some t) else pool
  | none => pool

/-- `on_timeout`'s cheap reject on the stored `old` (derived `PartialEq` of `Bitmap` is byte
equality). -/
def stale (old : Option TimeoutVote) (t : TimeoutVote) : Bool :=
  old.any (fun o => decide (o.view {o['staleAbove']} t.view) ||
    (decide (o.view {o['staleSame']} t.view) && hq o == hq t && o.load == t.load))

/-- `old.filter(|o| o.view == t.view)` is `Some`: equivocation evidence, no insertion. -/
def equivocates (old : Option TimeoutVote) (t : TimeoutVote) : Bool :=
  (old.filter (fun o => decide (o.view {o['equivocation']} t.view))).isSome

/-- Observations of one `on_timeout(t)` call. -/
structure TimeoutCall where
  /-- `Core.height` at entry. -/
  coreHeight : UInt64
  /-- `timeout_slot(t.signer).cloned()`. -/
  slot : Option (Option TimeoutVote)
  /-- `Core.high_pqc` at the carried-QC test. -/
  lock : Option Qc
  /-- `verify_qc_cached(qc)`, read only when `high_pqc != Some(qc)`. -/
  verified : Bool
  /-- `same_height(h0)` after `on_qc(qc, Timeout)`, read only when `t` carries a QC. -/
  same : Bool
  deriving DecidableEq

/-- `on_timeout(t)` reaches `timeout_insert(t)`. `v` is `self.verifier(&self.cfg)`. -/
def onTimeoutInserts (v : Verifier) (verify : Verify) (tmo : TmoArgs → List UInt8) (i : TimeoutCall)
    (t : TimeoutVote) : Bool :=
  if t.height {o['timeoutHeight']} i.coreHeight then false else
  match i.slot with
  | none => false
  | some old =>
    if stale old t then false else
    if !isOk (verifyTimeoutSignature v verify tmo t) then false else
    match t.highPqc with
    | none => !equivocates old t
    | some qc =>
      if decide (i.lock ≠ some qc) && !i.verified then false else
      if equivocates old t then false else i.same

end Sumeragi.CompiledTimeoutPoolProgram
"""


def generate(mir):
    actual, ops = extracted(mir)
    common.check_templates(actual, EXPECTED, "timeout pool")
    return render(ops)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled timeout pool matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
