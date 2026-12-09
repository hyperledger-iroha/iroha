#!/usr/bin/env python3
"""Compile the reducer's signing call sites from the pinned rustc MIR.

Purpose: the compiled signing log (`CompiledRules`) is honest only if every signature the
reducer makes with a consensus key comes from a reviewed site. This translator reads the
unoptimized dev-profile MIR of the `iroha_sumeragi` library and fails closed unless:

* the callers of `Core::sign` are exactly `answer_probe` (Echo), `send_proposal` (Proposal),
  `build_timeout` (Timeout) and `record_vote` (Commit). For each call it resolves the
  `SigningKind` operand to the enum constant (for `record_vote`: the arm of
  `match kind { Prepare => .., Commit => .. }` whose discriminant can reach the call; the call
  lies on the `kind != VoteKind::Prepare` edge) and follows the `preimage` operand through
  `Vec::deref` and `&` back to the single, never mutated `Vec<u8>` built by the preimage
  builder (`echo_preimage`, `prop_preimage`, `tmo_preimage`, `vote_preimage`);
* every call of a signing method (`sign`, `sign_prepare`, `sign_proposal`) of a `Signer` is
  one of: `Core::sign`'s `<dyn Signer as Signer>::sign(signer, preimage)`, `record_vote`'s
  `sign_prepare`, `send_proposal::{closure#7}`'s `sign_proposal`, the availability author's
  `PayloadAuthoring::prepare` (signing `availability::artifact::statement` bytes), and
  `<Self as Signer>::sign` in the provided bodies `Signer::sign_prepare` (`vote_preimage`
  of the constant `VoteKind::Prepare`) and `Signer::sign_proposal` (`prop_preimage`);
* no other function named `sign`, `sign_prepare` or `sign_proposal` is defined (no `Signer`
  implementation in the library), no other method of a `Signer` but `public_key` is called,
  and `Core::sign` or a `Signer` signing method is never referenced except by those calls;
* each builder starts with `signing_prefix(KIND_*)`, `signing_prefix` appends `TAG_SIG` and
  then the kind byte to an empty vector, and every other use of either buffer is an append
  (`push`, `extend_from_slice`, `put_epoch`, `enc_view`, the latter two append-only); the
  kind bytes (`KIND_*` constants, `VoteKind::byte`) are distinct and agree with the
  `SigningKind` label of each site; and the availability statement's first write
  (`b"sumeragi/availability/sign"`) and `TAG_SIG` are not prefixes of each other.

The table is emitted into `formal/lean/Sumeragi/CompiledSignSitesProgram.lean`. Debug-scope
and storage markers are skipped; cleanup blocks are not interpreted. Trusted: the semantics
of `Vec::with_capacity`/`push`/`extend_from_slice`, `statement`'s `put` closure, and that an
implementation of `Signer` overriding `sign_prepare`/`sign_proposal` signs the same bytes as
the provided body (the production `KeyPairSigner` in `iroha_core` overrides neither).

Usage: `--check` (compare with the generated file, exit 1 on any difference or unsupported
MIR), `--write` (regenerate), `--mir FILE` (use a retained reducer MIR instead of compiling).
Prerequisites: Python 3.11+, and for a fresh compile the pinned Rust toolchain.
"""
from __future__ import annotations

from functools import lru_cache
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import sumeragi_cert_cache_mir as common  # noqa: E402
import sumeragi_signing_trace_mir as trace  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledSignSitesProgram.lean"
SRC = "crates/iroha_sumeragi/src/"


def require(test, detail):
    if not test:
        raise Unsupported(f"sign sites MIR: {detail}")


# ---------------------------------------------------------------------------
# Expected inventory

# Callers of `Core::sign`: (SigningKind label, preimage builder of the signed bytes).
CORE_SIGN_CALLERS = {
    "intake::answer_probe": ("Echo", "echo_preimage"),
    "propose::send_proposal": ("Proposal", "prop_preimage"),
    "timeout::build_timeout": ("Timeout", "tmo_preimage"),
    "votes::record_vote": ("Commit", "vote_preimage"),
}

# Every call of a signing method of a `Signer`, with what it signs.
SIGNER_CALLS = {
    ("machine::sign", "<dyn Signer as Signer>::sign"): "argument",
    ("votes::record_vote", "<dyn Signer as Signer>::sign_prepare"): "provided",
    ("propose::send_proposal::{closure#7}", "<dyn Signer as Signer>::sign_proposal"): "provided",
    ("author::prepare", "<dyn Signer as Signer>::sign"): "statement",
    ("Signer::sign_prepare", "<Self as Signer>::sign"): "vote_preimage",
    ("Signer::sign_proposal", "<Self as Signer>::sign"): "prop_preimage",
}

# Provided bodies of the trait: method -> builder of the bytes passed to `self.sign`.
PROVIDED = {"sign_prepare": "vote_preimage", "sign_proposal": "prop_preimage"}

SIGNING = ("sign", "sign_prepare", "sign_proposal")
NONSIGNING = ("public_key",)
PREIMAGES = {"prop_preimage": "prop", "vote_preimage": "vote", "tmo_preimage": "tmo",
             "echo_preimage": "echo"}
APPEND = ("std::vec::Vec::<u8>::push", "std::vec::Vec::<u8>::extend_from_slice")
HELPERS = ("put_epoch", "enc_view", "put_len32", "put_bitmap")
AVAILABILITY_KINDS = {"PayloadManifest", "PayloadRow"}

# ---------------------------------------------------------------------------
# Items

_HEADER = re.compile(r"fn (.+?)\(((?:_\d+: .*?)?)\) -> (.+) \{")
_TOKEN = re.compile(r"::(sign|sign_prepare|sign_proposal)\b")
_CORE_SIGN = re.compile(r"(?:\w+::)*(?:<impl Core>|Core)::sign")
_SIGNER = re.compile(r"<(.+) as (?:[\w:]+::)?Signer>::(\w+)")
_SIGNER_ANY = re.compile(r" as (?:[\w:]+::)?Signer>::(\w+)\b")


def display(name):
    """`intake::<impl at ...>::answer_probe` -> `intake::answer_probe`."""
    if "::<impl at " in name:
        return name.split("::<impl at ", 1)[0] + "::" + name.split(">::", 1)[1]
    return name


@lru_cache(maxsize=2)
def _lines(mir):
    return tuple(mir.splitlines())


def _body(mir, lineno):
    """(name, params, ret, body) of the function whose header is at `lineno` (1-based)."""
    lines = _lines(mir)
    m = _HEADER.fullmatch(lines[lineno - 1])
    require(m, f"function header at line {lineno}")
    end = lineno
    while end < len(lines) and lines[end] != "}":
        end += 1
    require(end < len(lines), f"unterminated {m[1]}")
    return m[1], m[2], m[3], "\n".join(lines[lineno:end])


def _unique(mir, pattern, what):
    """The single function (lineno, name, params, ret, body) whose header matches `pattern`,
    ignoring compile-time (CTFE) copies identical to it."""
    hits = [i for i, line in enumerate(_lines(mir), 1)
            if line.startswith("fn ") and re.fullmatch(pattern, line)]
    require(hits, f"missing {what}")
    bodies = {_body(mir, i) for i in hits}
    require(len(bodies) == 1, f"{len(hits)} different definitions of {what}")
    return (hits[0], *_body(mir, hits[0]))


def _const_body(mir, pattern, what):
    hits = [i for i, line in enumerate(_lines(mir), 1)
            if line.startswith("const ") and re.fullmatch(pattern, line)]
    require(len(hits) == 1, f"{len(hits)} definitions of {what}")
    lines = _lines(mir)
    end = hits[0]
    while end < len(lines) and lines[end] != "}":
        end += 1
    return "\n".join(lines[hits[0]:end])


def _graph(name, body):
    _, blocks = trace._graph(name, body)
    return blocks


# ---------------------------------------------------------------------------
# Inventory scan over the whole MIR text

@lru_cache(maxsize=2)
def scan(mir):
    """Every `Core::sign` call and every `Signer` signing call, by caller.

    Returns (core, signer, definitions): `core` is [(caller, header line, row line, row)],
    `signer` is [(caller, callee, header line, row line, row)], `definitions` the functions
    named `sign`, `sign_prepare` or `sign_proposal`."""
    core, signer, definitions = [], [], []
    current = None
    for lineno, line in enumerate(_lines(mir), 1):
        if line.startswith("fn "):
            m = _HEADER.fullmatch(line)
            require(m, f"function header at line {lineno}")
            current = (display(m[1]), lineno)
            if _TOKEN.search(m[1]):
                definitions.append((display(m[1]), lineno, m[1], m[2], m[3]))
            continue
        if line == "}" or line.startswith(("const ", "static ", "alloc", "// ")):
            current = None
        for other in _SIGNER_ANY.findall(line):
            require(other in SIGNING + NONSIGNING, f"unknown Signer method {other} at line {lineno}")
        tokens = _TOKEN.findall(line)
        if not tokens:
            continue
        require(current is not None and line.startswith("        "),
                f"reference to a signing function outside a function body at line {lineno}")
        require(len(tokens) == 1, f"several signing references at line {lineno}")
        row = line.strip()
        call = trace._call(row)
        require(call is not None, f"signing function referenced without a call at line {lineno}: {row}")
        callee, args = call
        require(not _TOKEN.search(args), f"signing function passed as a value at line {lineno}")
        if _CORE_SIGN.fullmatch(callee):
            core.append((current[0], current[1], lineno, row))
        elif (m := _SIGNER.fullmatch(callee)) and m[2] in SIGNING:
            signer.append((current[0], callee, current[1], lineno, row))
        else:
            raise Unsupported(f"sign sites MIR: unreviewed signing callee {callee} at line {lineno}")
    return core, signer, definitions


def _definitions(mir):
    """The only functions named like a signing method: `Core::sign` and the provided bodies."""
    _, _, defs = scan(mir)
    names = sorted(d[0] for d in defs)
    require(names == ["Signer::sign_prepare", "Signer::sign_proposal", "machine::sign"],
            f"signing method definitions {names}")
    for caller, lineno, name, params, ret in defs:
        if caller == "machine::sign":
            require(re.fullmatch(r"machine::<impl at " + re.escape(SRC) + r"machine/mod\.rs:\d+:\d+: \d+:\d+>::sign",
                                 name), "Core::sign owner")
            require(params == "_1: &mut Core, _2: usize, _3: SigningKind, _4: u64, _5: u64, _6: &[u8]"
                    and ret == "std::option::Option<Signature>", "Core::sign signature")
        else:
            require(params.startswith("_1: &Self, ")
                    and ret == "std::result::Result<Signature, SigningError>", f"{caller} signature")


# ---------------------------------------------------------------------------
# Constants, variants and the domain prefix

def _bytes(literal, what):
    require(re.fullmatch(r"[ !#-\[\]-~]*", literal), f"{what} is not a plain ASCII literal")
    return [ord(c) for c in literal]


@lru_cache(maxsize=2)
def kind_constants(mir):
    found = {}
    for m in re.finditer(r"^const (KIND_\w+): u8 = const (\d+)_u8;$", mir, re.M):
        require(m[1] not in found, f"duplicate {m[1]}")
        found[m[1]] = int(m[2])
    require(found and len(set(found.values())) == len(found), f"kind bytes not distinct {found}")
    return found


@lru_cache(maxsize=2)
def tag_sig(mir):
    body = _const_body(mir, r"const TAG_SIG: &\[u8\] = \{", "TAG_SIG")
    blocks = _graph("TAG_SIG", body)
    require(sorted(blocks) == [0], "TAG_SIG blocks")
    rows = blocks[0][1]
    m = re.fullmatch(r'_2 = const b"(.*)";', rows[0]) if len(rows) == 4 else None
    require(m and rows[1:] == ["_1 = &(*_2);", "_0 = move _1 as &[u8] (PointerCoercion(Unsize, Implicit));",
                               "return;"], "TAG_SIG body")
    return _bytes(m[1], "TAG_SIG")


def _disc_table(what, blocks, subject, dst, value):
    """Decode `match subject { arm => dst = CONST }`: discriminant -> constant."""
    rows = blocks[0][1]
    require(len(rows) == 2, f"{what} entry")
    d = re.fullmatch(rf"(_\d+) = discriminant\({re.escape(subject)}\);", rows[0])
    s = d and re.fullmatch(rf"switchInt\(move {d[1]}\) -> \[((?:\d+: bb\d+, )+)otherwise: bb(\d+)\];", rows[1])
    require(s, f"{what} discriminant switch")
    require(blocks.get(int(s[2])) == (False, ["unreachable;"]), f"{what} otherwise edge")
    table, joins = {}, set()
    for disc, bb in re.findall(r"(\d+): bb(\d+)", s[1]):
        arm = blocks.get(int(bb))
        require(arm and not arm[0] and len(arm[1]) == 2, f"{what} arm bb{bb}")
        v = re.fullmatch(rf"{re.escape(dst)} = {value};", arm[1][0])
        g = re.fullmatch(r"goto -> bb(\d+);", arm[1][1])
        require(v and g, f"{what} arm bb{bb}: {arm[1]}")
        table[int(disc)] = v[1]
        joins.add(g[1])
    require(len(joins) == 1 and sorted(table) == list(range(len(table)))
            and len(set(table.values())) == len(table), f"{what} arms")
    return table


@lru_cache(maxsize=2)
def variants(mir, typ):
    """Discriminant -> variant name of `typ`, from its derived `Debug` impl."""
    _, name, params, ret, body = _unique(
        mir, r"fn [\w:]*<impl at " + re.escape(SRC) + r"[\w/]+\.rs:\d+:\d+: \d+:\d+>::fmt\(_1: &"
        + typ + r", _2: &mut Formatter<'_>\) -> std::result::Result<\(\), std::fmt::Error> \{", f"{typ} Debug")
    blocks = _graph(f"{typ}::fmt", body)
    return _disc_table(f"{typ} Debug", blocks, "(*_1)", "_3", r'const "(\w+)"')


@lru_cache(maxsize=2)
def vote_bytes(mir):
    """VoteKind discriminant -> kind byte, from `VoteKind::byte` and the `KIND_*` constants."""
    kinds = kind_constants(mir)
    _, name, params, ret, body = _unique(
        mir, r"fn message::<impl at " + re.escape(SRC) + r"message\.rs:\d+:\d+: \d+:\d+>::byte\(_1: VoteKind\) -> u8 \{",
        "VoteKind::byte")
    table = _disc_table("VoteKind::byte", _graph("VoteKind::byte", body), "_1", "_0",
                        r"const preimage::(KIND_\w+)")
    require(all(k in kinds for k in table.values()), "VoteKind::byte constants")
    names = variants(mir, "VoteKind")
    require(table.keys() == names.keys(), "VoteKind::byte arms")
    # The derived equality used by the guard is discriminant equality.
    _, _, _, _, eq = _unique(
        mir, r"fn message::<impl at " + re.escape(SRC) + r"message\.rs:\d+:\d+: \d+:\d+>::eq\(_1: &VoteKind, "
        r"_2: &VoteKind\) -> bool \{", "VoteKind PartialEq")
    blocks = _graph("VoteKind::eq", eq)
    require(sorted(blocks) == [0] and blocks[0][1] == trace.DISCRIMINANT_EQ, "VoteKind PartialEq rows")
    return {d: kinds[k] for d, k in table.items()}


def _uses(blocks, local):
    pattern = re.compile(rf"(?<![\w.]){local}\b")
    return [(bb, clean, i, row) for bb, (clean, rows) in blocks.items()
            for i, row in enumerate(rows) if pattern.search(row)]


def _defs(blocks, local):
    return [(bb, clean, i, row) for bb, (clean, rows) in blocks.items()
            for i, row in enumerate(rows) if row.split(" = ", 1)[0] == local and " = " in row]


def _single_def(what, blocks, local):
    ds = _defs(blocks, local)
    require(len(ds) == 1 and not ds[0][1], f"{what}: {local} has {len(ds)} definitions")
    return ds[0][0], ds[0][3]


def _frozen(what, blocks, local):
    """No write into `local` other than whole definitions, and no mutable or raw borrow of it."""
    word = re.compile(rf"(?<![\w.]){local}\b")
    for bb, (clean, rows) in blocks.items():
        for row in rows:
            if " = " in row:
                dst = row.split(" = ", 1)[0]
                require(dst == local or not word.search(dst), f"{what}: {local} written through {dst}")
            require(not re.search(rf"&(?:raw (?:const|mut)|mut) [(*]*{local}\b", row),
                    f"{what}: {local} mutably or raw borrowed")


def _immutable_param(what, blocks, local):
    require(not _defs(blocks, local), f"{what}: parameter {local} reassigned")
    _frozen(what, blocks, local)


@lru_cache(maxsize=8)
def _append_only(mir, helper):
    """`helper(_1: &mut Vec<u8>, ..)` only pushes and extends through `_1`, directly or through an
    earlier helper that does (`put_bitmap` calls `put_len32`)."""
    _, name, params, ret, body = _unique(mir, rf"fn {helper}\(.*\) -> \(\) \{{", helper)
    require(params.startswith("_1: &mut std::vec::Vec<u8>, ") and ret == "()", f"{helper} signature")
    blocks = _graph(helper, body)
    earlier = HELPERS[:HELPERS.index(helper)]
    for bb, clean, _, row in _uses(blocks, "_1"):
        call = trace._call(row)
        if call and call[0] in earlier:
            _append_only(mir, call[0])
        require(not clean and call and call[0] in APPEND + earlier and call[1].startswith("copy _1, ")
                and "_1" not in re.findall(r"_\d+", call[1].split(", ", 1)[1]), f"{helper} bb{bb}: {row}")


def _prefix_preserved(mir, what, blocks, local):
    """Every use of the buffer `local` except its definition appends to it or returns it."""
    for helper in HELPERS:
        _append_only(mir, helper)
    for bb, clean, i, row in _uses(blocks, local):
        if row.split(" = ", 1)[0] == local:
            continue  # the single definition, checked by the caller
        if clean:
            require(re.fullmatch(rf"drop\({local}\) -> .+;", row), f"{what} cleanup use {row}")
            continue
        if row == f"_0 = move {local};":
            require(blocks[bb][1][i + 1:] == ["return;"], f"{what}: return of {local}")
            continue
        m = re.fullmatch(rf"(_\d+) = &mut {local};", row)
        require(m, f"{what}: use of {local}: {row}")
        uses = [u for u in _uses(blocks, m[1]) if u[3] != row]
        require(len(_defs(blocks, m[1])) == 1 and len(uses) == 1, f"{what}: borrow {m[1]} of {local}")
        call = trace._call(uses[0][3])
        require(call and call[0] in APPEND + HELPERS
                and re.match(rf"(?:move|copy) {m[1]}(?:, |$)", call[1])
                and m[1] not in re.findall(r"_\d+", call[1].split(", ", 1)[-1] if ", " in call[1] else ""),
                f"{what}: {local} borrowed for {uses[0][3]}")


@lru_cache(maxsize=2)
def signing_prefix(mir):
    """`signing_prefix(kind, ..)`: an empty vector, then `TAG_SIG`, then `kind`, then appends."""
    _, name, params, ret, body = _unique(mir, r"fn signing_prefix\(.*\) -> std::vec::Vec<u8> \{", "signing_prefix")
    require(params == "_1: u8, _2: &Hash32, _3: &EpochId", "signing_prefix signature")
    blocks = _graph("signing_prefix", body)
    _immutable_param("signing_prefix", blocks, "_1")
    b0, b1, b2 = (blocks[k][1] if k in blocks and not blocks[k][0] else [] for k in (0, 1, 2))
    out = len(b0) == 1 and re.fullmatch(
        r"(_\d+) = std::vec::Vec::<u8>::with_capacity\(const \d+_usize\) -> \[return: bb1, unwind continue\];", b0[0])
    require(out, "signing_prefix bb0")
    v = out[1]
    tag = len(b1) == 3 and re.fullmatch(rf"(_\d+) = &mut {v};", b1[0])
    lit = tag and re.fullmatch(r"(_\d+) = const preimage::TAG_SIG;", b1[1])
    require(lit and re.fullmatch(rf"_\d+ = std::vec::Vec::<u8>::extend_from_slice\(move {tag[1]}, move {lit[1]}\) "
                                 r"-> \[return: bb2, unwind: bb\d+\];", b1[2]), "signing_prefix bb1 (TAG_SIG)")
    kind = len(b2) == 2 and re.fullmatch(rf"(_\d+) = &mut {v};", b2[0])
    require(kind and re.fullmatch(rf"_\d+ = std::vec::Vec::<u8>::push\(move {kind[1]}, copy _1\) "
                                  r"-> \[return: bb3, unwind: bb\d+\];", b2[1]), "signing_prefix bb2 (kind)")
    _single_def("signing_prefix", blocks, v)
    _prefix_preserved(mir, "signing_prefix", blocks, v)
    return tag_sig(mir)


@lru_cache(maxsize=2)
def builders(mir):
    """Each preimage builder's domain: ('const', KIND_*) or ('vote', None) for `VoteKind::byte(_1)`."""
    signing_prefix(mir)
    kinds = kind_constants(mir)
    out = {}
    for fn in PREIMAGES:
        _, name, params, ret, body = _unique(mir, rf"fn {fn}\(.*\) -> std::vec::Vec<u8> \{{", fn)
        blocks = _graph(fn, body)
        calls = [(bb, row) for bb, (clean, rows) in blocks.items() for row in rows
                 if not clean and (c := trace._call(row)) and c[0] == "signing_prefix"]
        require(len(calls) == 1, f"{fn}: {len(calls)} signing_prefix calls")
        m = re.fullmatch(r"(_\d+) = signing_prefix\((.+?), (?:copy|move) _\d+, (?:copy|move) _\d+\) "
                         r"-> \[return: bb\d+, unwind continue\];", calls[0][1])
        require(m, f"{fn}: signing_prefix call shape")
        _single_def(fn, blocks, m[1])
        _prefix_preserved(mir, fn, blocks, m[1])
        if k := re.fullmatch(r"const preimage::(KIND_\w+)", m[2]):
            require(k[1] in kinds, f"{fn}: unknown {k[1]}")
            out[fn] = ("const", k[1])
        elif k := re.fullmatch(r"move (_\d+)", m[2]):
            _, row = _single_def(fn, blocks, k[1])
            require(re.fullmatch(rf"{k[1]} = VoteKind::byte\(copy _1\) -> \[return: bb\d+, unwind continue\];", row)
                    and params.startswith("_1: VoteKind, "), f"{fn}: kind byte operand")
            _immutable_param(fn, blocks, "_1")
            out[fn] = ("vote", None)
        else:
            raise Unsupported(f"sign sites MIR: {fn}: kind operand {m[2]}")
    return out


@lru_cache(maxsize=2)
def statement_tag(mir):
    """The first write of `availability::artifact::statement`: its domain tag at offset 0."""
    _, name, params, ret, body = _unique(
        mir, r"fn statement\(_1: &BlockHeader, .*\) -> \(\[u8; 224\], usize\) \{", "availability statement")
    blocks = _graph("statement", body)
    rows = blocks[0][1]
    require(not blocks[0][0] and len(rows) == 10, "statement bb0")
    closure = re.fullmatch(r"(_\d+) = (\{closure@" + re.escape(SRC) + r"availability/artifact\.rs:[^}]+\}) "
                           r"\{ bytes: move (_\d+), at: move (_\d+) \};", rows[4])
    require(closure, "statement put closure")
    c, ty, b, a = closure[1], closure[2], closure[3], closure[4]
    arr = re.fullmatch(r"(_\d+) = \[const 0_u8; 224\];", rows[0])
    at = re.fullmatch(r"(_\d+) = const 0_usize;", rows[1])
    require(arr and at and rows[2] == f"{b} = &mut {arr[1]};" and rows[3] == f"{a} = &mut {at[1]};",
            "statement buffer and offset")
    f = re.fullmatch(rf"(_\d+) = &mut {c};", rows[5])
    t = re.fullmatch(r'(_\d+) = const b"(.*)";', rows[6])
    s = t and re.fullmatch(rf"(_\d+) = move {t[1]} as &\[u8\] \(PointerCoercion\(Unsize, Implicit\)\);", rows[7])
    p = s and re.fullmatch(rf"(_\d+) = \(move {s[1]},\);", rows[8])
    require(f and p and re.fullmatch(rf"_\d+ = <{re.escape(ty)} as FnMut<\(&\[u8\],\)>>::call_mut\(move {f[1]}, "
                                     rf"move {p[1]}\) -> \[return: bb1, unwind continue\];", rows[9]),
            "statement first put")
    return _bytes(t[2], "availability statement tag")


# ---------------------------------------------------------------------------
# Path-sensitive discriminant of the vote kind

def _promoted_variant(mir, reference, typ):
    m = re.fullmatch(r"const (?:[\w:]*<impl [^>]*>::)?(\w+)::promoted\[(\d+)\]", reference)
    require(m, f"promoted reference {reference}")
    body = _const_body(mir, r"const [\w:]*<impl at " + re.escape(SRC) + r"[\w/]+\.rs:\d+:\d+: \d+:\d+>::"
                       + m[1] + r"::promoted\[" + m[2] + r"\]: &" + typ + r" = \{", reference)
    blocks = _graph(reference, body)
    v = re.fullmatch(rf"_1 = {typ}::(\w+);", blocks[0][1][0]) if sorted(blocks) == [0] else None
    require(v and blocks[0][1][1:] == ["_0 = &_1;", "return;"], f"{reference} body")
    return v[1]


def _edges(mir, what, blocks, bb, state, subject, names):
    term = blocks[bb][1][-1]
    if term in ("return;", "unreachable;", "resume;"):
        return []
    if m := re.fullmatch(r"goto -> bb(\d+);", term):
        return [(int(m[1]), state)]
    if term.startswith("switchInt("):
        m = re.fullmatch(r"switchInt\((?:move|copy) (_\d+)\) -> \[((?:\d+: bb\d+, )*)otherwise: bb(\d+)\];", term)
        require(m, f"{what}: switch {term}")
        arms = [(int(v), int(t)) for v, t in re.findall(r"(\d+): bb(\d+)", m[2])]
        other = int(m[3])
        ds = _defs(blocks, m[1])
        if subject and len(ds) == 1 and ds[0][3] == f"{m[1]} = discriminant({subject});":
            listed = {v for v, _ in arms}
            return [(t, state & {v}) for v, t in arms] + [(other, state - listed)]
        call = trace._call(ds[0][3]) if len(ds) == 1 else None
        if subject and call and call[0] == "<VoteKind as PartialEq>::eq":
            ops = re.fullmatch(r"move (_\d+), move (_\d+)", call[1])
            require(ops and [v for v, _ in arms] == [0], f"{what}: VoteKind guard shape {term}")
            left = _single_def(what, blocks, ops[1])[1]
            right = _single_def(what, blocks, ops[2])[1]
            require(left == f"{ops[1]} = &{subject};", f"{what}: guard operand {left}")
            r = re.fullmatch(rf"{ops[2]} = (const .+);", right)
            require(r, f"{what}: guard constant {right}")
            variant = _promoted_variant(mir, r[1], "VoteKind")
            disc = {n: d for d, n in names.items()}
            require(variant in disc, f"{what}: unknown VoteKind::{variant}")
            hit = frozenset({disc[variant]})
            return [(arms[0][1], state - hit), (other, state & hit)]
        return [(t, state) for _, t in arms] + [(other, state)]
    # A call, assert or drop: its only normal successor is the `return`/`success` edge.
    m = re.fullmatch(r".+? -> (?:\[(\w+): bb(\d+), unwind(?:: bb\d+| continue| unreachable| terminate\(cleanup\))\]|"
                     r"unwind(?: continue| unreachable|: bb\d+| terminate\(cleanup\)));", term)
    require(m and m[1] in (None, "return", "success"), f"{what}: terminator {term}")
    return [(int(m[2]), state)] if m[1] else []


def _states(mir, what, blocks, subject, names):
    """The discriminants of the immutable `subject` with which each normal block is reached."""
    full = frozenset(names) if subject else frozenset({0})
    state, todo = {0: full}, [0]
    while todo:
        bb = todo.pop()
        require(bb in blocks and not blocks[bb][0], f"{what}: normal edge to bb{bb}")
        for target, s in _edges(mir, what, blocks, bb, state[bb], subject, names):
            if not s:
                continue
            new = state.get(target, frozenset()) | s
            if new != state.get(target):
                state[target] = new
                todo.append(target)
    return state


# ---------------------------------------------------------------------------
# Site analysis

_VEC_DEREF = re.compile(r"(_\d+) = <std::vec::Vec<u8> as Deref>::deref\(copy (_\d+)\) "
                        r"-> \[return: bb\d+, unwind(?:: bb\d+| continue)\];")


def _vec_builder(what, blocks, operand):
    """Follow `operand = Vec::deref(&buf)` to the single, never mutated `buf = builder(..)`."""
    _, row = _single_def(what, blocks, operand)
    m = _VEC_DEREF.fullmatch(row)
    require(m, f"{what}: preimage operand {row}")
    _, ref = _single_def(what, blocks, m[2])
    r = re.fullmatch(rf"{m[2]} = &(_\d+);", ref)
    require(r, f"{what}: preimage reference {ref}")
    _frozen(what, blocks, r[1])
    _, built = _single_def(what, blocks, r[1])
    call = trace._call(built)
    require(call, f"{what}: preimage buffer {built}")
    return call


def _call_block(what, blocks, row):
    hits = [bb for bb, (clean, rows) in blocks.items() if rows[-1] == row]
    require(len(hits) == 1 and not blocks[hits[0]][0], f"{what}: call is not one normal terminator")
    return hits[0]


def _vote_subject(what, params, blocks, builder, args):
    """The vote kind the builder reads: a constant variant, or an immutable `VoteKind` parameter."""
    first = args.split(", ", 1)[0]
    m = re.fullmatch(r"(?:copy|move) (_\d+)", first)
    require(m, f"{what}: vote kind operand {first}")
    if re.search(rf"(?:^|, ){m[1]}: VoteKind(?:,|$)", params):
        _immutable_param(what, blocks, m[1])
        return m[1], None
    _, row = _single_def(what, blocks, m[1])
    c = re.fullmatch(rf"{m[1]} = VoteKind::(\w+);", row)
    require(c, f"{what}: vote kind {row}")
    return None, c[1]


def _domain_bytes(mir, what, params, blocks, call, reach):
    """The kind bytes the builder `call` writes after `TAG_SIG` on the paths in `reach`."""
    builder, args = call
    require(builder in PREIMAGES, f"{what}: preimage builder {builder}")
    kind, const = builders(mir)[builder]
    if kind == "const":
        return builder, {kind_constants(mir)[const]}, None
    subject, variant = _vote_subject(what, params, blocks, builder, args)
    table, names = vote_bytes(mir), variants(mir, "VoteKind")
    if variant is not None:
        disc = {n: d for d, n in names.items()}
        require(variant in disc, f"{what}: unknown VoteKind::{variant}")
        return builder, {table[disc[variant]]}, None
    return builder, {table[d] for d in reach}, subject


def _label(mir, what, blocks, operand, states, at):
    """The `SigningKind` constants the operand can hold at block `at`."""
    _, row = _single_def(what, blocks, operand)
    if m := re.fullmatch(rf"{operand} = SigningKind::(\w+);", row):
        return {m[1]}
    m = re.fullmatch(rf"{operand} = copy (_\d+);", row)
    require(m, f"{what}: SigningKind operand {row}")
    _frozen(what, blocks, m[1])
    found = set()
    for bb, clean, _, d in _defs(blocks, m[1]):
        k = re.fullmatch(rf"{m[1]} = SigningKind::(\w+);", d)
        require(k and not clean, f"{what}: SigningKind choice {d}")
        arm = states.get(bb, frozenset())
        require(len(arm) == 1, f"{what}: SigningKind arm bb{bb} is not fixed by the vote kind")
        if arm & states[at]:
            found.add(k[1])
    return found


_CORE_CALL = re.compile(r"(_\d+) = (?:\w+::)*(?:<impl Core>|Core)::sign\(copy _1, (?:copy|move) _\d+, move (_\d+), "
                        r"(?:copy|move) _\d+, (?:copy|move) _\d+, copy (_\d+)\) "
                        r"-> \[return: bb\d+, unwind(?:: bb\d+| continue)\];")


def core_site(mir, caller, header, row):
    """(label, builder, kind byte) of one `Core::sign` call."""
    name, params, ret, body = _body(mir, header)
    require(params.startswith("_1: &mut Core"), f"{caller}: Core::sign from a non-Core function")
    blocks = _graph(caller, body)
    m = _CORE_CALL.fullmatch(row)
    require(m, f"{caller}: Core::sign call shape {row}")
    at = _call_block(caller, blocks, row)
    call = _vec_builder(caller, blocks, m[3])
    subject = None
    if call[0] == "vote_preimage":
        subject, _ = _vote_subject(caller, params, blocks, call[0], call[1])
    names = variants(mir, "VoteKind")
    states = _states(mir, caller, blocks, subject, names)
    require(at in states, f"{caller}: Core::sign call unreachable")
    reach = states[at]
    builder, bytes_, _ = _domain_bytes(mir, caller, params, blocks, call, reach)
    labels = _label(mir, caller, blocks, m[2], states, at)
    require(len(labels) == 1, f"{caller}: SigningKind not determined: {sorted(labels)}")
    require(len(bytes_) == 1, f"{caller}: kind byte not determined: {sorted(bytes_)}")
    return labels.pop(), builder, bytes_.pop()


CORE_SIGN_BODY = """
0 _13 = &((*_1).6: std::vec::Vec<machine::LocalKey>); | _12 = <std::vec::Vec<machine::LocalKey> as Deref>::deref(move _13) -> [return: bb1, unwind continue];
1 _11 = core::slice::<impl [machine::LocalKey]>::get::<usize>(copy _12, copy _2) -> [return: bb2, unwind continue];
2 _10 = <std::option::Option<&machine::LocalKey> as Try>::branch(move _11) -> [return: bb3, unwind continue];
3 _14 = discriminant(_10); | switchInt(move _14) -> [0: bb5, 1: bb6, otherwise: bb4];
4 unreachable;
5 _15 = copy ((_10 as Continue).0: &machine::LocalKey); | _9 = &((*_15).1: std::option::Option<std::sync::Arc<dyn crypto::Signer>>); | _8 = std::option::Option::<Arc<dyn Signer>>::as_ref(move _9) -> [return: bb7, unwind continue];
6 _0 = <std::option::Option<Signature> as FromResidual<std::option::Option<Infallible>>>::from_residual(const std::option::Option::<Infallible>::None) -> [return: bb13, unwind continue];
7 _7 = <std::option::Option<&Arc<dyn Signer>> as Try>::branch(move _8) -> [return: bb8, unwind continue];
8 _16 = discriminant(_7); | switchInt(move _16) -> [0: bb9, 1: bb10, otherwise: bb4];
9 _17 = copy ((_7 as Continue).0: &std::sync::Arc<dyn crypto::Signer>); | _19 = <Arc<dyn Signer> as Deref>::deref(copy _17) -> [return: bb11, unwind continue];
10 _0 = <std::option::Option<Signature> as FromResidual<std::option::Option<Infallible>>>::from_residual(const std::option::Option::<Infallible>::None) -> [return: bb13, unwind continue];
11 _18 = <dyn Signer as Signer>::sign(copy _19, copy _6) -> [return: bb12, unwind continue];
12 _0 = Core::signing_outcome(copy _1, copy _3, copy _4, copy _5, copy _18) -> [return: bb13, unwind continue];
13 return;
"""


def core_sign_body(mir, header):
    """`Core::sign` signs its `preimage` argument `_6` unchanged with `self.keys[slot].signer`;
    the `SigningKind` `_3` reaches only `signing_outcome`."""
    name, params, ret, body = _body(mir, header)
    blocks = _graph("Core::sign", body)
    expected = {int(line.split(" ", 1)[0]): line.split(" ", 1)[1].split(" | ")
                for line in CORE_SIGN_BODY.strip().splitlines()}
    require(blocks == {bb: (False, rows) for bb, rows in expected.items()}, "Core::sign body")


def provided_body(mir, caller, header, row):
    """The builder and kind byte of `self.sign(..)` in a provided `Signer` method."""
    name, params, ret, body = _body(mir, header)
    blocks = _graph(caller, body)
    m = re.fullmatch(r"_0 = <Self as Signer>::sign\(copy _1, copy (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];", row)
    require(m, f"{caller}: self.sign call shape {row}")
    at = _call_block(caller, blocks, row)
    call = _vec_builder(caller, blocks, m[1])
    states = _states(mir, caller, blocks, None, variants(mir, "VoteKind"))
    require(at in states, f"{caller}: self.sign unreachable")
    builder, bytes_, subject = _domain_bytes(mir, caller, params, blocks, call, frozenset())
    require(subject is None and len(bytes_) == 1, f"{caller}: kind byte not a constant")
    return builder, bytes_.pop()


_INDEX = re.compile(r"(_\d+) = <\[u8; 224\] as Index<RangeTo<usize>>>::index\(move (_\d+), move _\d+\) "
                    r"-> \[return: bb\d+, unwind(?:: bb\d+| continue)\];")


def availability_site(mir, caller, header, row):
    """`signer.sign(&message[..used])` where `(message, used) = statement(..)`; the labels built."""
    name, params, ret, body = _body(mir, header)
    require(re.fullmatch(r"author::<impl at " + re.escape(SRC) + r"availability/artifact/author\.rs:\d+:\d+: \d+:\d+>::prepare",
                         name) and params.startswith("_1: &mut PayloadAuthoring, ") and params.endswith("_6: &dyn Signer"),
            "availability author signature")
    blocks = _graph(caller, body)
    m = re.fullmatch(r"(_\d+) = <dyn Signer as Signer>::sign\(copy _6, copy (_\d+)\) "
                     r"-> \[return: bb\d+, unwind(?:: bb\d+| continue)\];", row)
    require(m, f"{caller}: sign call shape {row}")
    _immutable_param(caller, blocks, "_6")
    _call_block(caller, blocks, row)
    _, idx = _single_def(caller, blocks, m[2])
    i = _INDEX.fullmatch(idx)
    require(i, f"{caller}: signed slice {idx}")
    _, ref = _single_def(caller, blocks, i[2])
    r = re.fullmatch(rf"{i[2]} = &(_\d+);", ref)
    require(r, f"{caller}: signed array reference {ref}")
    _frozen(caller, blocks, r[1])
    _, arr = _single_def(caller, blocks, r[1])
    a = re.fullmatch(rf"{r[1]} = copy \((_\d+)\.0: \[u8; 224\]\);", arr)
    require(a, f"{caller}: signed array {arr}")
    _frozen(caller, blocks, a[1])
    _, built = _single_def(caller, blocks, a[1])
    call = trace._call(built)
    require(call and call[0] == "statement", f"{caller}: signed bytes {built}")
    labels = {k for _, rows in blocks.values() for r_ in rows for k in re.findall(r"\bSigningKind::(\w+)\b", r_)}
    require(labels == AVAILABILITY_KINDS, f"{caller}: SigningKind constants {sorted(labels)}")
    return statement_tag(mir), sorted(labels)


def _snake(variant):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", variant).upper()


@lru_cache(maxsize=2)
def checked(mir):
    core, signer, _ = scan(mir)
    _definitions(mir)
    kinds = kind_constants(mir)
    labels = variants(mir, "SigningKind")
    tag = signing_prefix(mir)
    # Callers of Core::sign.
    sites = {}
    for caller, header, lineno, row in core:
        require(caller in CORE_SIGN_CALLERS, f"unlisted Core::sign caller {caller}")
        require(caller not in sites, f"second Core::sign call in {caller}")
        sites[caller] = (*core_site(mir, caller, header, row), lineno)
    require(sites.keys() == CORE_SIGN_CALLERS.keys(),
            f"Core::sign callers missing {sorted(CORE_SIGN_CALLERS.keys() - sites.keys())}")
    for caller, (label, builder) in CORE_SIGN_CALLERS.items():
        got = sites[caller]
        require(got[:2] == (label, builder), f"{caller} signs {got[0]} over {got[1]}, expected {label} over {builder}")
        require(kinds.get("KIND_" + _snake(label)) == got[2], f"{caller}: kind byte {got[2]} is not {label}'s")
    # Signing calls on a Signer.
    calls, provided = {}, {}
    for caller, callee, header, lineno, row in signer:
        key = (caller, callee)
        require(key in SIGNER_CALLS, f"unlisted Signer signing call {callee} in {caller}")
        require(key not in calls, f"second {callee} in {caller}")
        what = SIGNER_CALLS[key]
        if what == "argument":
            core_sign_body(mir, header)
            calls[key] = ("argument", None, lineno)
        elif what == "statement":
            calls[key] = ("statement", availability_site(mir, caller, header, row), lineno)
        elif what == "provided":
            calls[key] = ("provided", None, lineno)
        else:
            builder, byte = provided_body(mir, caller, header, row)
            require(builder == what, f"{caller} signs {builder}")
            provided[caller.split("::", 1)[1]] = (builder, byte, lineno)
            calls[key] = (builder, byte, lineno)
    require(calls.keys() == SIGNER_CALLS.keys(),
            f"Signer signing calls missing {sorted(SIGNER_CALLS.keys() - calls.keys())}")
    require(provided.keys() == PROVIDED.keys(), "provided bodies")
    expected_bytes = {"sign_prepare": kinds.get("KIND_PREPARE"), "sign_proposal": kinds.get("KIND_PROPOSAL")}
    for method, (builder, byte, _) in provided.items():
        require(builder == PROVIDED[method] and byte == expected_bytes[method], f"Signer::{method} signs {builder} {byte}")
    # Domains: TAG_SIG ‖ kind for every consensus message, distinct bytes, a disjoint availability tag.
    domain = {v for v in labels.values() if "KIND_" + _snake(v) in kinds}
    require(len(domain) == len(kinds), f"KIND_* constants without a SigningKind {sorted(kinds)}")
    avail = calls[("author::prepare", "<dyn Signer as Signer>::sign")][1][0]
    require(not avail[:len(tag)] == tag and not tag[:len(avail)] == avail,
            "availability statement tag overlaps TAG_SIG")
    require(AVAILABILITY_KINDS <= set(labels.values()) and not AVAILABILITY_KINDS & domain, "availability kinds")
    return {"sites": sites, "calls": calls, "provided": provided, "kinds": kinds, "labels": labels,
            "tag": tag, "availability": avail}


# ---------------------------------------------------------------------------
# Generation

def _lower(variant):
    return variant[0].lower() + variant[1:]


_METHOD = {"sign": "sign", "sign_prepare": "signPrepare", "sign_proposal": "signProposal"}


def _nat_list(values):
    return "[" + ", ".join(str(v) for v in values) + "]"


def generate(mir):
    f = checked(mir)
    labels = [f["labels"][d] for d in sorted(f["labels"])]
    kinds = f["kinds"]
    byte_rows = []
    for v in labels:
        k = kinds.get("KIND_" + _snake(v))
        byte_rows.append(f"  | .{_lower(v)} => {'some ' + str(k) if k is not None else 'none'}")
    site_rows = []
    for caller in sorted(f["sites"]):
        label, builder, byte, _ = f["sites"][caller]
        site_rows.append(f'  ⟨"{caller}", .{_lower(label)}, .{PREIMAGES[builder]}, {byte}⟩')
    call_rows = []
    for (caller, callee) in sorted(f["calls"]):
        what, data, _ = f["calls"][(caller, callee)]
        method = _METHOD[callee.rsplit("::", 1)[1]]
        if what == "argument":
            pre, byte = "argument", "none"
        elif what == "statement":
            pre, byte = "statement", "none"
        elif what == "provided":
            builder, b, _ = f["provided"][callee.rsplit("::", 1)[1]]
            pre, byte = PREIMAGES[builder], f"some {b}"
        else:
            pre, byte = PREIMAGES[what], f"some {data}"
        call_rows.append(f'  ⟨"{caller}", .{method}, .{pre}, {byte}⟩')
    provided_rows = [f"(.{_METHOD[m]}, .{PREIMAGES[b]}, {byte})"
                     for m, (b, byte, _) in sorted(f["provided"].items())]
    domain = [v for v in labels if "KIND_" + _snake(v) in kinds]
    site_kinds = ", ".join(f".{_lower(f['sites'][c][0])}" for c in sorted(f["sites"]))
    tag_text = "".join(chr(b) for b in f["tag"])
    avail_text = "".join(chr(b) for b in f["availability"])
    return f"""-- Generated by scripts/formal/sumeragi_sign_sites_mir.py from the pinned reducer MIR. Do not edit.

/-! # Compiled signing call sites of the reducer

The complete inventory, read from the unoptimized MIR of the `iroha_sumeragi` library, of
the calls of `Core::sign` and of the calls of a signing method (`sign`, `sign_prepare`,
`sign_proposal`) of a `Signer`. The translator fails closed on any other caller, call,
reference, `Signer` method, provided method or `Signer` implementation in the library.

For each `Core::sign` site: the `api::SigningKind` operand (a constant, or for `record_vote`
the arm of `match kind` whose vote-kind discriminant reaches the call, which lies on the
`kind != VoteKind::Prepare` edge), the builder of the `Vec<u8>` passed as `preimage` (followed
through `Vec::deref` and `&` to its single, never mutated definition), and the kind byte that
builder writes after `TAG_SIG`. `Core::sign` hands its `preimage` argument unchanged to
`<dyn Signer as Signer>::sign`; the `SigningKind` operand is passed only to
`signing_outcome`. Each builder starts with `signing_prefix(kind)`, which appends `TAG_SIG`
(`"{tag_text}"`) and then the kind byte to an empty vector; every later use of the buffer is an
append. The availability author signs `statement` bytes, whose first write is
`"{avail_text}"`.

Trusted, not checked: `Vec::with_capacity` returns an empty vector, `push` and
`extend_from_slice` append, `statement`'s `put` closure writes at its running offset, and a
`Signer` implementation that overrides `sign_prepare` or `sign_proposal` signs the bytes of
the provided body. Key use outside this library is not covered. -/
namespace Sumeragi.CompiledSignSitesProgram

/-- `api::SigningKind` in discriminant order (its derived `Debug` impl). -/
inductive SigningKind where
  | {" | ".join(_lower(v) for v in labels)}
  deriving DecidableEq, Repr

/-- Every `SigningKind`. -/
def SigningKind.all : List SigningKind := [{", ".join("." + _lower(v) for v in labels)}]

theorem SigningKind.mem_all (k : SigningKind) : k ∈ SigningKind.all := by
  cases k <;> decide

/-- `preimage::KIND_*`, the byte after `TAG_SIG`, for the kinds signed in that domain. -/
def SigningKind.byte? : SigningKind → Option Nat
{chr(10).join(byte_rows)}

/-- The builder of the signed bytes. `argument`: `Core::sign` signs its `preimage` argument;
`statement`: a prefix of `availability::artifact::statement`'s array. -/
inductive Preimage where
  | prop | vote | tmo | echo | argument | statement
  deriving DecidableEq, Repr

/-- Signing methods of `Signer`. -/
inductive Method where
  | sign | signPrepare | signProposal
  deriving DecidableEq, Repr

/-- `preimage::TAG_SIG`. -/
def tagSig : List Nat := {_nat_list(f["tag"])}

/-- The first write of `availability::artifact::statement`, at offset zero. -/
def availabilityTag : List Nat := {_nat_list(f["availability"])}

/-- One call of `Core::sign`: the calling function, the `SigningKind` it passes, the builder of
its `preimage` argument and the kind byte that builder writes after `TAG_SIG`. -/
structure Site where
  caller : String
  kind : SigningKind
  preimage : Preimage
  kindByte : Nat
  deriving Repr

/-- Every call of `Core::sign` in the reducer. -/
def coreSignSites : List Site := [
{("," + chr(10)).join(site_rows)}]

/-- One call of a signing method of a `Signer`: the calling function, the method, the builder
of the signed bytes and the byte after `TAG_SIG` (`none`: `Core::sign`'s argument, whose byte
is the site's, or an availability statement). `sign_prepare` and `sign_proposal` are
dispatched to the provided bodies listed in `providedBodies`. -/
structure SignerCall where
  caller : String
  method : Method
  preimage : Preimage
  kindByte : Option Nat
  deriving Repr

/-- Every call of `sign`, `sign_prepare` or `sign_proposal` on a `Signer` in the library. -/
def signerCalls : List SignerCall := [
{("," + chr(10)).join(call_rows)}]

/-- The provided bodies `Signer::sign_prepare` and `Signer::sign_proposal`: `self.sign` of this
builder's bytes, with this kind byte (`sign_prepare` builds `vote_preimage(Prepare, ..)`). -/
def providedBodies : List (Method × Preimage × Nat) := [{", ".join(provided_rows)}]

/-- The `SigningKind` constants built by `PayloadAuthoring::prepare` (refusal reports only). -/
def availabilityKinds : List SigningKind := [{", ".join("." + _lower(v) for v in sorted(AVAILABILITY_KINDS))}]

/-- The kinds signed under `TAG_SIG`. -/
def tagSigKinds : List SigningKind := [{", ".join("." + _lower(v) for v in domain)}]

theorem coreSignSites_kinds : coreSignSites.map Site.kind = [{site_kinds}] := rfl

theorem coreSignSites_byte : ∀ s ∈ coreSignSites, s.kind.byte? = some s.kindByte := by decide

theorem coreSignSites_tagSig : ∀ s ∈ coreSignSites, s.kind ∈ tagSigKinds := by decide

theorem coreSignSites_bytes_nodup : (coreSignSites.map Site.kindByte).Nodup := by decide

theorem byte_injective :
    ∀ a ∈ SigningKind.all, ∀ b ∈ SigningKind.all, a.byte?.isSome = true → a.byte? = b.byte? → a = b := by
  decide

theorem byte_isSome_iff : ∀ k ∈ SigningKind.all, k.byte?.isSome = true ↔ k ∈ tagSigKinds := by decide

theorem providedBodies_byte :
    ∀ p ∈ providedBodies, ∃ k ∈ tagSigKinds, k.byte? = some p.2.2 := by decide

theorem availabilityKinds_untagged : ∀ k ∈ availabilityKinds, k.byte? = none := by decide

theorem tags_not_prefix :
    tagSig.isPrefixOf availabilityTag = false ∧ availabilityTag.isPrefixOf tagSig = false := by decide

end Sumeragi.CompiledSignSitesProgram
"""


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled sign sites match reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
