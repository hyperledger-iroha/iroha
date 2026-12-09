#!/usr/bin/env python3
"""Compile the reducer's timeout signing preimage (`tmo_preimage`) from the pinned rustc MIR.

Purpose: the verifier settings of the compiled safety results (`CompiledRules.Base.tmo`,
`VerifierContracts.TcSetting.tmo`) took the bytes of `tmo_preimage` as a free function. This
translator reads the unoptimized dev-profile MIR of the `iroha_sumeragi` library and emits the
byte programs of `tmo_preimage` and of the two other fixed-layout signing preimages that are
not compiled elsewhere (`prop_preimage`, `echo_preimage`) into
`formal/lean/Sumeragi/TmoEncoderProgram.lean`. `vote_preimage` is compiled by
`sumeragi_pool_mir.py` (`CompiledPoolProgram.voteBytes`).

Each builder is executed symbolically through `signing_prefix`, `put_epoch` and `enc_view`.
The interpreted calls are `Vec::<u8>::with_capacity` (an empty vector), `push` and
`extend_from_slice` (appends), `u64::to_be_bytes` (`VotePreimage.be64`) and `Hash32::as_bytes`
(its body is checked to return the 32-byte array). `enc_view` is the only branching body: its
`switchInt` on the discriminant of the `Option<u64>` parameter becomes a Lean `match`. Every
other statement, call, terminator or basic block fails closed (`Unsupported`); cleanup blocks
may only drop the vector being built and resume. Field layouts (`EpochId`, `TimeoutCert`,
`TimeoutVote`, `Qc`, `Core`) are recovered from the MIR's own aggregates.

The call link. Every mention of `tmo_preimage` in the MIR must be its definition or one of
exactly three calls, each with the argument sources that the Lean programs pass to their `tmo`
parameter:

* `Verifier::verify_tc_inner::{closure#2}` (the groups of `verify_aggregate_multi`): the
  captured TC's `instance`, `epoch`, `height`, `view` and the group key `hq`, returning
  `(pks, bytes)` (`CompiledTcVerifierProgram.tmoGroups`);
* `TimeoutVote::preimage` (called by `verify_timeout_signature`): the vote's `instance`,
  `epoch`, `height`, `view` and `TimeoutVote::hq(self)` (`CompiledFormTcProgram.preimage`);
* `Core::build_timeout`: `self.instance`, `self.cfg.epoch.id`, `self.height`, the parameter
  `w` and `high_pqc.as_ref().map(|qc| qc.view)` (`CompiledSigningProgram.buildTimeoutRequest`'s
  `message`); the `TimeoutVote` it returns rereads `self.instance`, `self.cfg.epoch.id` and
  `self.height`, and takes `view: w` and `high_pqc`, so its `preimage()` has the signed
  arguments when `Core::sign` leaves those three fields unchanged (the `ctx ctx` frame of
  `CompiledTimeoutPool.PoolStep.own`).

Trusted, not checked: `Vec::with_capacity` returns an empty vector, `push`/`extend_from_slice`
append, `u64::to_be_bytes` and `u32::to_be_bytes` are big endian, `u32::try_from(len)
.unwrap_or(u32::MAX)` saturates, `PtrMetadata` of a byte slice is its length,
`Bitmap::as_bytes` (body checked) returns the bitmap's bytes, `Option`'s discriminants are `None = 0` and
`Some = 1`, and the tuple, field and reference rows mean what they say.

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
import sumeragi_sign_sites_mir as sites  # noqa: E402
import sumeragi_signing_trace_mir as trace  # noqa: E402
from sumeragi_reducer_mir import Unsupported  # noqa: E402

reader = common.reader
ROOT = common.ROOT
OUTPUT = ROOT / "formal/lean/Sumeragi/TmoEncoderProgram.lean"
SRC = "crates/iroha_sumeragi/src/"


def require(test, detail):
    if not test:
        raise Unsupported(f"tmo encoder MIR: {detail}")


# ---------------------------------------------------------------------------
# Expected builders: signature, debug names, Lean argument structure and field reads.

BUILDERS = {
    "tmo_preimage": (
        "_1: &Hash32, _2: &EpochId, _3: u64, _4: u64, _5: std::option::Option<u64>, _6: &types::Bitmap",
        ["instance", "epoch", "height", "view", "hq", "load"],
        "CompiledTcVerifierProgram.TmoArgs",
        [("hash", "a.instanceId"), ("epoch", "a"), ("u64", "a.height"), ("u64", "a.view"),
         ("optu64", "a.hq"), ("bitmap", "a.load")],
    ),
    "prop_preimage": (
        "_1: &Hash32, _2: &EpochId, _3: u64, _4: u64, _5: &Hash32, _6: &Hash32",
        ["instance", "epoch", "height", "view", "bh", "ad"],
        "PropArgs",
        [("hash", "a.instanceId"), ("epoch", "a"), ("u64", "a.height"), ("u64", "a.view"),
         ("hash", "a.blockHash"), ("hash", "a.availabilityDigest")],
    ),
    "echo_preimage": (
        "_1: &Hash32, _2: &EpochId, _3: u64, _4: u64",
        ["instance", "epoch", "nonce", "height"],
        "EchoArgs",
        [("hash", "a.instanceId"), ("epoch", "a"), ("u64", "a.nonce"), ("u64", "a.height")],
    ),
}

HELPERS = {
    "signing_prefix": ("_1: u8, _2: &Hash32, _3: &EpochId", "std::vec::Vec<u8>",
                       ["kind", "instance", "epoch"]),
    "put_epoch": ("_1: &mut std::vec::Vec<u8>, _2: &EpochId", "()", ["out", "epoch"]),
    "enc_view": ("_1: &mut std::vec::Vec<u8>, _2: std::option::Option<u64>", "()", ["out", "view"]),
    "put_bitmap": ("_1: &mut std::vec::Vec<u8>, _2: &types::Bitmap", "()", ["out", "bitmap"]),
    "put_len32": ("_1: &mut std::vec::Vec<u8>, _2: usize", "()", ["out", "len"]),
}

# `u32::try_from(len).unwrap_or(u32::MAX)` of `put_len32`, as a Lean `UInt32`.
U32_MAX = 4294967295

CALLERS = ("crypto::verify_tc_inner::{closure#2}", "message::preimage", "timeout::build_timeout")

OPERAND = r"(?:copy|move) (_\d+)"
UNWIND = r"unwind(?: continue|: bb(\d+))"


# ---------------------------------------------------------------------------
# Layouts

@lru_cache(maxsize=2)
def layout(mir, name):
    """Field index -> field name of struct `name`, from every aggregate `= name { .. }`."""
    found = set()
    for m in re.finditer(r"^        _\d+ = " + re.escape(name) + r" \{ (.+) \};$", mir, re.M):
        fields = tuple(part.split(": ", 1)[0] for part in m[1].split(", "))
        require(all(re.fullmatch(r"\w+", f) for f in fields), f"{name} aggregate fields {fields}")
        found.add(fields)
    require(len(found) == 1, f"{len(found)} different {name} aggregate layouts")
    return found.pop()


def field_index(mir, struct, field):
    names = layout(mir, struct)
    require(field in names and names.count(field) == 1, f"{struct} has no single field {field}")
    return names.index(field)


@lru_cache(maxsize=2)
def kinds(mir):
    return sites.kind_constants(mir)


@lru_cache(maxsize=2)
def bitmap_bytes(mir):
    """`Bitmap::as_bytes` returns its byte vector dereferenced to a slice (the runtime body)."""
    pattern = (r"fn types::<impl at " + re.escape(SRC) + r"types\.rs:\d+:\d+: \d+:\d+>::as_bytes\(_1: &types::Bitmap\) "
               r"-> &\[u8\] \{")
    lines = sites._lines(mir)
    hits = [i for i, line in enumerate(lines, 1) if line.startswith("fn ") and re.fullmatch(pattern, line)]
    runtime = [i for i in hits if i < 2 or lines[i - 2] != "// MIR FOR CTFE"]
    require(len(runtime) == 1, f"{len(runtime)} runtime definitions of Bitmap::as_bytes")
    _, _, _, body = sites._body(mir, runtime[0])
    blocks = sites._graph("Bitmap::as_bytes", body)
    require(blocks == {0: (False, ["_2 = &((*_1).0: std::vec::Vec<u8>);",
                                   "_0 = <std::vec::Vec<u8> as Deref>::deref(copy _2) -> [return: bb1, unwind continue];"]),
                       1: (False, ["return;"])}, "Bitmap::as_bytes body")
    return True


@lru_cache(maxsize=2)
def hash_bytes(mir):
    """`Hash32::as_bytes` returns its 32-byte array field (the runtime body; the `MIR FOR CTFE`
    copy is not executed at run time)."""
    pattern = (r"fn types::<impl at " + re.escape(SRC) + r"types\.rs:\d+:\d+: \d+:\d+>::as_bytes\(_1: &Hash32\) "
               r"-> &\[u8; 32\] \{")
    lines = sites._lines(mir)
    hits = [i for i, line in enumerate(lines, 1) if line.startswith("fn ") and re.fullmatch(pattern, line)]
    runtime = [i for i in hits if i < 2 or lines[i - 2] != "// MIR FOR CTFE"]
    require(len(runtime) == 1, f"{len(runtime)} runtime definitions of Hash32::as_bytes")
    _, _, _, body = sites._body(mir, runtime[0])
    blocks = sites._graph("Hash32::as_bytes", body)
    require(blocks == {0: (False, ["_0 = &((*_1).0: [u8; 32]);", "return;"])}, "Hash32::as_bytes body")
    return True


def _debug_names(what, body, count):
    names = {}
    for line in body.splitlines():
        m = re.fullmatch(r"    debug (\w+) => (_\d+);", line)
        if m and m[2] in {f"_{i}" for i in range(1, count + 1)}:
            require(m[2] not in names, f"{what}: two debug names for {m[2]}")
            names[m[2]] = m[1]
    return [names.get(f"_{i}") for i in range(1, count + 1)]


@lru_cache(maxsize=8)
def function(mir, fn):
    """(params, ret, blocks) of a builder or helper, with its signature and debug names checked."""
    if fn in BUILDERS:
        params_ok, debug, _, args = BUILDERS[fn]
        ret_ok = "std::vec::Vec<u8>"
    else:
        params_ok, ret_ok, debug = HELPERS[fn]
    _, name, params, ret, body = sites._unique(mir, rf"fn {fn}\(.*\) -> .+ \{{", fn)
    require(name == fn and params == params_ok and ret == ret_ok, f"{fn} signature {params} -> {ret}")
    require(_debug_names(fn, body, len(debug)) == debug, f"{fn} parameter names")
    return sites._graph(fn, body)


# ---------------------------------------------------------------------------
# Symbolic execution of the byte builders

class Machine:
    """Typed symbolic values: ('vec', id), ('bytes', lean), ('byte', lean), ('u64', lean),
    ('hash', lean), ('epoch', prefix), ('optu64', lean), ('disc', lean), ('bitmap', lean),
    ('usize', lean), ('tryu32', lean), ('u32', lean), ('unit', None)."""

    def __init__(self, mir):
        self.mir = mir
        self.vecs = {}
        self.fresh = 0
        self.refs = []  # per active function: locals that only borrow a vector

    def new_vec(self):
        self.fresh += 1
        self.vecs[self.fresh] = []
        return ("vec", self.fresh)

    @staticmethod
    def typed(term, kind, what):
        require(isinstance(term, tuple) and term[0] == kind, f"{what}: expected {kind}, got {term}")
        return term[1]

    def read(self, env, op, what):
        m = re.fullmatch(OPERAND, op)
        require(m, f"{what}: operand {op}")
        require(m[1] in env, f"{what}: uninitialized {m[1]}")
        return env[m[1]]

    def statement(self, fn, env, row, payload):
        """Interpret one non-terminator row."""
        m = re.fullmatch(r"(_\d+) = (.+);", row)
        require(m, f"{fn}: statement {row}")
        dst, rhs = m[1], m[2]
        epoch = field_index(self.mir, "EpochId", "epoch"), field_index(self.mir, "EpochId", "context")
        if r := re.fullmatch(r"&mut (_\d+)", rhs):
            require(r[1] in env, f"{fn}: borrow of uninitialized {r[1]}")
            self.typed(env[r[1]], "vec", f"{fn} {row}")
            env[dst] = env[r[1]]
            self.refs[-1].add(dst)
        elif r := re.fullmatch(r"&(_\d+)", rhs):
            require(r[1] in env, f"{fn}: borrow of uninitialized {r[1]}")
            self.typed(env[r[1]], "bytes", f"{fn} {row}")
            env[dst] = env[r[1]]
        elif r := re.fullmatch(r"(?:copy|move) (_\d+) as &\[u8\] \(PointerCoercion\(Unsize, Implicit\)\)", rhs):
            require(r[1] in env, f"{fn}: coercion of uninitialized {r[1]}")
            self.typed(env[r[1]], "bytes", f"{fn} {row}")
            env[dst] = env[r[1]]
        elif rhs == "const preimage::TAG_SIG":
            env[dst] = ("bytes", "tagSig")
        elif r := re.fullmatch(r"copy \(\(\*(_\d+)\)\.(\d+): u64\)", rhs):
            prefix = self.typed(env.get(r[1]), "epoch", f"{fn} {row}")
            require(int(r[2]) == epoch[0], f"{fn}: EpochId field {r[2]} is not `epoch`")
            env[dst] = ("u64", f"{prefix}.epoch")
        elif r := re.fullmatch(r"&\(\(\*(_\d+)\)\.(\d+): types::Hash32\)", rhs):
            prefix = self.typed(env.get(r[1]), "epoch", f"{fn} {row}")
            require(int(r[2]) == epoch[1], f"{fn}: EpochId field {r[2]} is not `context`")
            env[dst] = ("hash", f"{prefix}.epochContext")
        elif r := re.fullmatch(r"discriminant\((_\d+)\)", rhs):
            env[dst] = ("disc", self.typed(env.get(r[1]), "optu64", f"{fn} {row}"))
        elif r := re.fullmatch(r"copy \(\((_\d+) as Some\)\.0: u64\)", rhs):
            require(payload is not None and payload[0] == r[1], f"{fn}: Some payload read outside its arm: {row}")
            env[dst] = ("u64", payload[1])
        elif r := re.fullmatch(r"PtrMetadata\(copy (_\d+)\)", rhs):
            # The length of a byte slice.
            bytes_ = self.typed(env.get(r[1]), "bytes", f"{fn} {row}")
            require(re.fullmatch(r"[\w.]+", bytes_), f"{fn}: length of a compound slice {row}")
            env[dst] = ("usize", f"{bytes_}.length")
        elif r := re.fullmatch(r"move (_\d+)", rhs):
            require(r[1] in env, f"{fn}: move of uninitialized {r[1]}")
            self.typed(env[r[1]], "vec", f"{fn} {row}")
            env[dst] = env[r[1]]
        else:
            raise Unsupported(f"tmo encoder MIR: {fn}: unsupported statement {row}")

    def call(self, fn, env, callee, args, row):
        argv = args.split(", ") if args else []
        if callee == "std::vec::Vec::<u8>::with_capacity":
            require(len(argv) == 1 and re.fullmatch(r"const \d+_usize", argv[0]), f"{fn}: {row}")
            return self.new_vec()
        if callee == "std::vec::Vec::<u8>::extend_from_slice":
            require(len(argv) == 2, f"{fn}: {row}")
            vec = self.typed(self.read(env, argv[0], fn), "vec", f"{fn} {row}")
            self.vecs[vec].append(self.typed(self.read(env, argv[1], fn), "bytes", f"{fn} {row}"))
            return ("unit", None)
        if callee == "std::vec::Vec::<u8>::push":
            require(len(argv) == 2, f"{fn}: {row}")
            vec = self.typed(self.read(env, argv[0], fn), "vec", f"{fn} {row}")
            if c := re.fullmatch(r"const (\d+)_u8", argv[1]):
                byte = c[1]
            else:
                byte = self.typed(self.read(env, argv[1], fn), "byte", f"{fn} {row}")
            self.vecs[vec].append(f"[{byte}]")
            return ("unit", None)
        if callee == "core::num::<impl u64>::to_be_bytes":
            require(len(argv) == 1, f"{fn}: {row}")
            return ("bytes", "VotePreimage.be64 " + self.typed(self.read(env, argv[0], fn), "u64", f"{fn} {row}"))
        if callee == "types::Bitmap::as_bytes":
            require(len(argv) == 1 and bitmap_bytes(self.mir), f"{fn}: {row}")
            return ("bytes", self.typed(self.read(env, argv[0], fn), "bitmap", f"{fn} {row}"))
        if callee == "<u32 as TryFrom<usize>>::try_from":
            require(len(argv) == 1, f"{fn}: {row}")
            return ("tryu32", self.typed(self.read(env, argv[0], fn), "usize", f"{fn} {row}"))
        if callee == "std::result::Result::<u32, TryFromIntError>::unwrap_or":
            require(len(argv) == 2 and argv[1] == "const core::num::<impl u32>::MAX", f"{fn}: {row}")
            n = self.typed(self.read(env, argv[0], fn), "tryu32", f"{fn} {row}")
            return ("u32", f"UInt32.ofNat (min {n} {U32_MAX})")
        if callee == "core::num::<impl u32>::to_be_bytes":
            require(len(argv) == 1, f"{fn}: {row}")
            return ("bytes", f"be32 ({self.typed(self.read(env, argv[0], fn), 'u32', f'{fn} {row}')})")
        if callee == "put_bitmap" and fn == "tmo_preimage":
            require(len(argv) == 2, f"{fn}: {row}")
            return self.execute("put_bitmap", [self.read(env, a, fn) for a in argv])
        if callee == "put_len32" and fn == "put_bitmap":
            require(len(argv) == 2, f"{fn}: {row}")
            return self.execute("put_len32", [self.read(env, a, fn) for a in argv])
        if callee == "Hash32::as_bytes":
            require(len(argv) == 1 and hash_bytes(self.mir), f"{fn}: {row}")
            return ("bytes", self.typed(self.read(env, argv[0], fn), "hash", f"{fn} {row}") + ".toList")
        if callee == "signing_prefix" and fn in BUILDERS:
            require(len(argv) == 3, f"{fn}: {row}")
            k = re.fullmatch(r"const preimage::(KIND_\w+)", argv[0])
            require(k and k[1] in kinds(self.mir), f"{fn}: kind operand {argv[0]}")
            return self.execute("signing_prefix", [("byte", str(kinds(self.mir)[k[1]])),
                                                   self.read(env, argv[1], fn), self.read(env, argv[2], fn)])
        if callee == "put_epoch" and fn == "signing_prefix":
            require(len(argv) == 2, f"{fn}: {row}")
            return self.execute("put_epoch", [self.read(env, a, fn) for a in argv])
        if callee == "enc_view" and fn == "tmo_preimage":
            require(len(argv) == 2, f"{fn}: {row}")
            return self.execute("enc_view", [self.read(env, a, fn) for a in argv])
        raise Unsupported(f"tmo encoder MIR: {fn}: unsupported call {callee}")

    def execute(self, fn, args):
        """Run `fn` on typed arguments; return its result. Appends go to the argument vectors."""
        blocks = function(self.mir, fn)
        env = {f"_{i}": arg for i, arg in enumerate(args, 1)}
        self.refs.append({local for local, arg in env.items() if arg[0] == "vec"})
        visited, cleanups = set(), set()
        result = self.path(fn, blocks, env, 0, visited, cleanups, None)
        normal = {bb for bb, (clean, _) in blocks.items() if not clean}
        require(visited == normal, f"{fn}: uninterpreted basic blocks {sorted(normal - visited)}")
        self.cleanup(fn, blocks, env, cleanups)
        self.refs.pop()
        return result

    def path(self, fn, blocks, env, bb, visited, cleanups, payload):
        """Follow one control path from `bb` to `return`; a switch forks into a Lean `match`."""
        seen = set()
        while True:
            require(bb in blocks and not blocks[bb][0], f"{fn}: normal edge to bb{bb}")
            require(bb not in seen, f"{fn}: cycle at bb{bb}")
            seen.add(bb)
            visited.add(bb)
            rows = blocks[bb][1]
            for row in rows[:-1]:
                self.statement(fn, env, row, payload)
            term = rows[-1]
            if term == "return;":
                return env.get("_0", ("unit", None))
            if g := re.fullmatch(r"goto -> bb(\d+);", term):
                bb = int(g[1])
                continue
            if s := re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: bb(\d+), 1: bb(\d+), otherwise: bb(\d+)\];", term):
                return self.fork(fn, blocks, env, s, visited, cleanups)
            m = re.fullmatch(r"(_\d+) = (.+) -> \[return: bb(\d+), " + UNWIND + r"\];", term)
            require(m, f"{fn}: unsupported terminator {term}")
            call = trace._call(term)
            require(call, f"{fn}: unsupported terminator {term}")
            env[m[1]] = self.call(fn, env, call[0], call[1], term)
            if m[4]:
                cleanups.add(int(m[4]))
            bb = int(m[3])

    def fork(self, fn, blocks, env, s, visited, cleanups):
        """`switchInt` on the discriminant of an `Option<u64>` argument: `None = 0`, `Some = 1`."""
        option = self.typed(env.get(s[1]), "disc", f"{fn} switch")
        source = [k for k, v in env.items() if v == ("optu64", option)]
        require(len(source) == 1, f"{fn}: switched option has {len(source)} sources")
        require(blocks.get(int(s[4])) == (False, ["unreachable;"]), f"{fn}: otherwise edge")
        visited.add(int(s[4]))
        vectors = sorted({v[1] for v in env.values() if v[0] == "vec"})
        require(len(vectors) == 1, f"{fn}: {len(vectors)} vectors at the switch")
        vec = vectors[0]
        before = list(self.vecs[vec])
        arms = []
        for target, payload in ((int(s[2]), None), (int(s[3]), (source[0], "w"))):
            self.vecs[vec] = []
            result = self.path(fn, blocks, dict(env), target, visited, cleanups, payload)
            require(result == ("unit", None), f"{fn}: an arm returns a value")
            arms.append(self.vecs[vec])
        none_arm, some_arm = (" ++ ".join(arm) if arm else "[]" for arm in arms)
        self.vecs[vec] = before + [f"(match {option} with | none => {none_arm} | some w => {some_arm})"]
        return ("unit", None)

    def cleanup(self, fn, blocks, env, heads):
        """Cleanup blocks drop the vector being built (its owning local, not a borrow) and resume;
        nothing else."""
        cleaned = set()
        for head in heads:
            require(head in blocks and blocks[head][0], f"{fn}: unwind edge to normal bb{head}")
            rows = blocks[head][1]
            d = re.fullmatch(r"drop\((_\d+)\) -> \[return: bb(\d+), unwind terminate\(cleanup\)\];", rows[0])
            require(len(rows) == 1 and d and d[1] in env and env[d[1]][0] == "vec" and d[1] not in self.refs[-1],
                    f"{fn}: cleanup bb{head}")
            tail = int(d[2])
            require(blocks.get(tail) == (True, ["resume;"]), f"{fn}: cleanup tail bb{tail}")
            cleaned.update((head, tail))
        clean = {bb for bb, (c, _) in blocks.items() if c}
        require(clean == cleaned, f"{fn}: uninterpreted cleanup blocks {sorted(clean - cleaned)}")


@lru_cache(maxsize=2)
def encoders(mir):
    """Builder -> list of Lean append segments."""
    tag = sites.tag_sig(mir)
    out = {"tag": tag}
    for fn, (_, _, _, args) in BUILDERS.items():
        machine = Machine(mir)
        result = machine.execute(fn, list(args))
        vec = Machine.typed(result, "vec", f"{fn} result")
        out[fn] = machine.vecs[vec]
    return out


# ---------------------------------------------------------------------------
# The call link

def _defs(blocks, local):
    return [row for clean, rows in blocks.values() for row in rows
            if not clean and row.split(" = ", 1)[0] == local and " = " in row]


def _one(what, blocks, local):
    rows = _defs(blocks, local)
    require(len(rows) == 1, f"{what}: {local} has {len(rows)} definitions")
    return rows[0]


@lru_cache(maxsize=2)
def call_rows(mir):
    """Every `tmo_preimage` call: caller -> (header line, call row). Any other mention fails."""
    found = {}
    current = None
    for lineno, line in enumerate(sites._lines(mir), 1):
        if line.startswith("fn "):
            m = sites._HEADER.fullmatch(line)
            require(m, f"function header at line {lineno}")
            current = (sites.display(m[1]), lineno)
            if "tmo_preimage" in line:
                require(m[1] == "tmo_preimage", f"unexpected definition mentioning tmo_preimage at line {lineno}")
            continue
        if line == "}" or line.startswith(("const ", "static ", "alloc", "// ")):
            current = None
        if "tmo_preimage" not in line:
            continue
        require(current is not None and line.startswith("        "),
                f"tmo_preimage mentioned outside a function body at line {lineno}")
        row = line.strip()
        call = trace._call(row)
        require(call is not None and call[0] == "tmo_preimage", f"tmo_preimage used without a call at line {lineno}")
        require("tmo_preimage" not in call[1], f"tmo_preimage passed as a value at line {lineno}")
        require(current[0] in CALLERS, f"unlisted tmo_preimage caller {current[0]}")
        require(current[0] not in found, f"second tmo_preimage call in {current[0]}")
        found[current[0]] = (current[1], row)
    require(set(found) == set(CALLERS), f"tmo_preimage callers missing {sorted(set(CALLERS) - set(found))}")
    return found


def _caller_blocks(mir, caller):
    header, row = call_rows(mir)[caller]
    name, params, ret, body = sites._body(mir, header)
    return name, params, ret, sites._graph(caller, body), row


def _args(what, row):
    m = re.fullmatch(r"(_\d+) = tmo_preimage\(((?:(?:copy|move) _\d+, ){5}(?:copy|move) _\d+)\) "
                     r"-> \[return: bb(\d+), " + UNWIND + r"\];", row)
    require(m, f"{what}: call shape {row}")
    return m[1], [re.fullmatch(OPERAND, a)[1] for a in m[2].split(", ")], int(m[3])


def _field_ref(mir, what, blocks, local, struct, base, borrow, typ):
    """`local = &((*base).i: typ)` or `local = copy ((*base).i: typ)`; returns the field name."""
    row = _one(what, blocks, local)
    form = "&" if borrow else "copy "
    m = re.fullmatch(rf"{local} = {re.escape(form)}\(\(\*({base})\)\.(\d+): {re.escape(typ)}\);", row)
    require(m, f"{what}: {local} source {row}")
    return layout(mir, struct)[int(m[2])], m[1]


def link_verify_groups(mir):
    """`verify_tc_inner::{closure#2}`: `((hq, load), pks) -> (pks, tmo_preimage(tc.., hq, &Bitmap::from_bytes(load.to_vec())))`."""
    what = "verify_tc_inner::{closure#2}"
    name, params, ret, blocks, row = _caller_blocks(mir, CALLERS[0])
    require(re.fullmatch(r"crypto::<impl at " + re.escape(SRC) + r"crypto\.rs:\d+:\d+: \d+:\d+>::verify_tc_inner::"
                         r"\{closure#2\}", name), f"{what} owner {name}")
    require(params.endswith(", _2: ((std::option::Option<u64>, &[u8]), std::vec::Vec<&PublicKey>)")
            and ret == "(std::vec::Vec<&PublicKey>, std::vec::Vec<u8>)", f"{what} signature")
    out, args, nxt = _args(what, row)
    tc = r"_\d+"
    fields = []
    for local, typ, borrow in zip(args[:4], ("types::Hash32", "types::EpochId", "u64", "u64"),
                                  (True, True, False, False)):
        field, base = _field_ref(mir, what, blocks, local, "TimeoutCert", tc, borrow, typ)
        require(_one(what, blocks, base) == f"{base} = no_retag copy ((*_1).0: &message::TimeoutCert);",
                f"{what}: {base} is not the captured TC")
        fields.append(field)
    require(fields == ["instance", "epoch", "height", "view"], f"{what}: TC fields {fields}")
    key = "(_2.0: (std::option::Option<u64>, &[u8]))"
    require(_one(what, blocks, args[4]) == f"{args[4]} = copy ({key}.0: std::option::Option<u64>);",
            f"{what}: hq is not the group key's")
    # The load: a bitmap of exactly the group key's bytes.
    borrow = re.fullmatch(rf"{args[5]} = &(_\d+);", _one(what, blocks, args[5]))
    require(borrow, f"{what}: load is not a borrowed local")
    built = re.fullmatch(rf"{borrow[1]} = types::Bitmap::from_bytes\(move (_\d+)\) -> \[return: bb\d+, {UNWIND}\];",
                         _one(what, blocks, borrow[1]))
    require(built, f"{what}: load is not Bitmap::from_bytes")
    vec = re.fullmatch(rf"{built[1]} = std::slice::<impl \[u8\]>::to_vec\(copy (_\d+)\) -> \[return: bb\d+, {UNWIND}\];",
                       _one(what, blocks, built[1]))
    require(vec and _one(what, blocks, vec[1]) == f"{vec[1]} = copy ({key}.1: &[u8]);",
            f"{what}: load bytes are not the group key's")
    # The result pairs the group's keys with the bytes; the load bitmap is dropped.
    ret_rows = blocks.get(nxt)
    pks = ret_rows and re.fullmatch(rf"_0 = \(move (_\d+), move {out}\);", ret_rows[1][0])
    drop = ret_rows and re.fullmatch(rf"drop\({borrow[1]}\) -> \[return: bb(\d+), {UNWIND}\];", ret_rows[1][-1])
    tail = drop and blocks.get(int(drop[1]))
    require(ret_rows and not ret_rows[0] and pks and len(ret_rows[1]) == 2 and drop and tail and not tail[0]
            and tail[1][-1] == "return;"
            and all(re.fullmatch(r"_\d+ = const (?:true|false);", r) for r in tail[1][:-1]), f"{what}: result")
    moved = _one(what, blocks, pks[1])
    src = re.fullmatch(rf"{pks[1]} = move (_\d+);", moved)
    require(src and _one(what, blocks, src[1]) == f"{src[1]} = move (_2.1: std::vec::Vec<&types::PublicKey>);",
            f"{what}: keys are not the group's")
    return ("crypto::verify_tc_inner::{closure#2}",
            ["tc.instance", "tc.epoch", "tc.height", "tc.view", "group.hq", "group.load"])


def link_vote_preimage(mir):
    """`TimeoutVote::preimage`: `tmo_preimage(self.instance, self.epoch, self.height, self.view, self.hq())`."""
    what = "TimeoutVote::preimage"
    name, params, ret, blocks, row = _caller_blocks(mir, CALLERS[1])
    require(re.fullmatch(r"message::<impl at " + re.escape(SRC) + r"message\.rs:\d+:\d+: \d+:\d+>::preimage", name)
            and params == "_1: &TimeoutVote" and ret == "std::vec::Vec<u8>", f"{what} signature")
    out, args, nxt = _args(what, row)
    require(out == "_0" and blocks.get(nxt) == (False, ["return;"]), f"{what}: result")
    fields = []
    for local, typ, borrow in zip(args[:4], ("types::Hash32", "types::EpochId", "u64", "u64"),
                                  (True, True, False, False)):
        field, base = _field_ref(mir, what, blocks, local, "TimeoutVote", "_1", borrow, typ)
        fields.append(field)
    require(fields == ["instance", "epoch", "height", "view"], f"{what}: vote fields {fields}")
    require(re.fullmatch(rf"{args[4]} = TimeoutVote::hq\(copy _1\) -> \[return: bb\d+, {UNWIND}\];",
                         _one(what, blocks, args[4])), f"{what}: hq is not TimeoutVote::hq(self)")
    field, _ = _field_ref(mir, what, blocks, args[5], "TimeoutVote", "_1", True, "types::Bitmap")
    require(field == "load", f"{what}: load is not self.load")
    return ("message::TimeoutVote::preimage",
            ["vote.instance", "vote.epoch", "vote.height", "vote.view", "vote.hq", "vote.load"])


def _cfg_epoch(mir, what, blocks, local):
    """`local = &((*p).1: types::EpochId)` or `copy (..)`, with `p` the box pointer of
    `self.cfg.epoch` (`HeightConfig.0: Box<EpochConfig>`)."""
    row = _one(what, blocks, local)
    m = re.fullmatch(rf"{local} = (?:&|copy )\(\(\*(_\d+)\)\.(\d+): types::EpochId\);", row)
    require(m, f"{what}: {local} source {row}")
    ptr = re.fullmatch(rf"{m[1]} = copy \((_\d+)\.0: std::ptr::Unique<types::EpochConfig>\) as \*const "
                       r"types::EpochConfig \(BoxDerefTransmute\);", _one(what, blocks, m[1]))
    require(ptr, f"{what}: {m[1]} is not a box pointer")
    cfg = field_index(mir, "Core", "cfg")
    require(_one(what, blocks, ptr[1]) == f"{ptr[1]} = no_retag copy (((*_1).{cfg}: types::HeightConfig).0: "
            "std::boxed::Box<types::EpochConfig>);", f"{what}: {ptr[1]} is not self.cfg.epoch")
    return m[2]


def link_build_timeout(mir):
    """`Core::build_timeout`: the signed arguments and the returned vote's fields."""
    what = "Core::build_timeout"
    name, params, ret, blocks, row = _caller_blocks(mir, CALLERS[2])
    require(re.fullmatch(r"timeout::<impl at " + re.escape(SRC) + r"machine/timeout\.rs:\d+:\d+: \d+:\d+>::build_timeout",
                         name)
            and params == "_1: &mut Core, _2: Me, _3: u64, _4: std::option::Option<Qc>, _5: types::Bitmap"
            and ret == "std::option::Option<TimeoutVote>", f"{what} signature")
    out, args, _ = _args(what, row)
    instance, height = field_index(mir, "Core", "instance"), field_index(mir, "Core", "height")
    require(_one(what, blocks, args[0]) == f"{args[0]} = &((*_1).{instance}: types::Hash32);",
            f"{what}: instance is not self.instance")
    epoch_field = _cfg_epoch(mir, what, blocks, args[1])
    require(_one(what, blocks, args[2]) == f"{args[2]} = copy ((*_1).{height}: u64);",
            f"{what}: height is not self.height")
    require(args[3] == "_3", f"{what}: view is not the parameter w")
    hq = re.fullmatch(rf"{args[4]} = std::option::Option::<&Qc>::map::<u64, (\{{closure@{re.escape(SRC)}"
                      r"machine/timeout\.rs:[^}]+\})>\(move (_\d+), const ZeroSized: \1\) -> \[return: bb\d+, "
                      + UNWIND + r"\];", _one(what, blocks, args[4]))
    require(hq, f"{what}: hq is not a map of the carried QC")
    ref = re.fullmatch(rf"{hq[2]} = std::option::Option::<Qc>::as_ref\(move (_\d+)\) -> \[return: bb\d+, "
                       + UNWIND + r"\];", _one(what, blocks, hq[2]))
    require(ref and _one(what, blocks, ref[1]) == f"{ref[1]} = &_4;", f"{what}: hq does not read high_pqc")
    view = field_index(mir, "Qc", "view")
    _, cname, cparams, cret, cbody = sites._unique(
        mir, r"fn timeout::<impl at " + re.escape(SRC) + r"machine/timeout\.rs:\d+:\d+: \d+:\d+>::build_timeout::"
        r"\{closure#0\}\(.*\) -> u64 \{", "build_timeout::{closure#0}")
    require(sites._graph("build_timeout::{closure#0}", cbody)
            == {0: (False, [f"_0 = copy ((*_2).{view}: u64);", "return;"])}
            and cparams.endswith(", _2: &Qc"), f"{what}: the hq closure does not read qc.view")
    # The returned vote.
    agg = [r for clean, rows in blocks.values() for r in rows if not clean and " = TimeoutVote { " in r]
    require(len(agg) == 1, f"{what}: {len(agg)} TimeoutVote aggregates")
    m = re.fullmatch(r"(_\d+) = TimeoutVote \{ (.+) \};", agg[0])
    parts = dict(p.split(": ", 1) for p in m[2].split(", ")) if m else {}
    require(m and list(parts) == list(layout(mir, "TimeoutVote")), f"{what}: vote aggregate {agg}")
    src = {k: re.fullmatch(OPERAND, v) for k, v in parts.items()}
    require(all(src.values()), f"{what}: vote operands {parts}")
    require(_one(what, blocks, src["instance"][1]) == f"{src['instance'][1]} = copy ((*_1).{instance}: types::Hash32);",
            f"{what}: vote instance is not self.instance")
    require(_cfg_epoch(mir, what, blocks, src["epoch"][1]) == epoch_field, f"{what}: vote epoch is not cfg.epoch.id")
    require(_one(what, blocks, src["height"][1]) == f"{src['height'][1]} = copy ((*_1).{height}: u64);",
            f"{what}: vote height is not self.height")
    require(src["view"][1] == "_3", f"{what}: vote view is not w")
    require(_one(what, blocks, src["high_pqc"][1]) == f"{src['high_pqc'][1]} = move _4;",
            f"{what}: vote high_pqc is not the carried QC")
    # The signed load is the parameter, and the returned vote carries the same parameter.
    require(_one(what, blocks, args[5]) == f"{args[5]} = &_5;", f"{what}: signed load is not the parameter")
    require(_one(what, blocks, src["load"][1]) == f"{src['load'][1]} = move _5;",
            f"{what}: vote load is not the signed load")
    require(not any(re.search(r"&mut _5\b", r) for clean, rows in blocks.values() for r in rows if not clean),
            f"{what}: the load parameter is mutably borrowed")
    return ("timeout::build_timeout",
            ["self.instance", "self.cfg.epoch.id", "self.height", "w", "high_pqc.map(view)", "load"])


@lru_cache(maxsize=2)
def call_link(mir):
    return [link_verify_groups(mir), link_vote_preimage(mir), link_build_timeout(mir)]


# ---------------------------------------------------------------------------
# Output

STRUCTS = {
    "PropArgs": ("The arguments of `prop_preimage(instance, epoch, height, view, bh, ad)`.",
                 [("instanceId", "VotePreimage.Hash32"), ("epoch", "UInt64"), ("epochContext", "VotePreimage.Hash32"),
                  ("height", "UInt64"), ("view", "UInt64"), ("blockHash", "VotePreimage.Hash32"),
                  ("availabilityDigest", "VotePreimage.Hash32")]),
    "EchoArgs": ("The arguments of `echo_preimage(instance, epoch, nonce, height)`.",
                 [("instanceId", "VotePreimage.Hash32"), ("epoch", "UInt64"), ("epochContext", "VotePreimage.Hash32"),
                  ("nonce", "UInt64"), ("height", "UInt64")]),
}

LEAN_NAMES = {"tmo_preimage": "tmoBytes", "prop_preimage": "propBytes", "echo_preimage": "echoBytes"}


def generate(mir):
    enc = encoders(mir)
    link = call_link(mir)
    k = kinds(mir)
    out = ["-- Generated by scripts/formal/sumeragi_tmo_encoder_mir.py from the pinned reducer MIR. Do not edit.",
           "import Sumeragi.CompiledTcVerifierProgram", "",
           "/-! # Compiled signing preimages: `tmo_preimage`, `prop_preimage`, `echo_preimage`",
           "",
           "The byte programs of `preimage::tmo_preimage`, `prop_preimage` and `echo_preimage`",
           "(`crates/iroha_sumeragi/src/preimage.rs`) through `signing_prefix`, `put_epoch` and",
           "`enc_view`, read from the reducer's dev-profile MIR. `Vec::with_capacity` is the empty list,",
           "`push`/`extend_from_slice` append, `u64::to_be_bytes` is `VotePreimage.be64`,",
           "`u32::to_be_bytes` is `be32`, `u32::try_from(len).unwrap_or(u32::MAX)` is",
           "`UInt32.ofNat (min len (2^32 - 1))`, the load bitmap (`put_bitmap`, `put_len32`) is its",
           "byte list `a.load` and",
           "`Hash32::as_bytes` is the 32 bytes of the hash (trusted collection and integer semantics).",
           "`vote_preimage` is `CompiledPoolProgram.voteBytes` (`sumeragi_pool_mir.py`).",
           "",
           "`tmoCallSites` lists every call of `tmo_preimage` in the reducer with the source of each",
           "argument: the translator fails closed on any other caller or argument. -/",
           "namespace Sumeragi.TmoEncoderProgram", "",
           "open CompiledTcVerifierProgram (TmoArgs)", "",
           "/-- `u32::to_be_bytes`: the four big-endian bytes. -/",
           "def be32 (x : UInt32) : List UInt8 :=",
           "  [UInt8.ofNat (x.toNat / 16777216), UInt8.ofNat (x.toNat / 65536), UInt8.ofNat (x.toNat / 256),",
           "    UInt8.ofNat x.toNat]", "",
           "/-- `preimage::TAG_SIG`. -/",
           "def tagSig : List UInt8 := [" + ", ".join(str(b) for b in enc["tag"]) + "]", ""]
    for name in ("KIND_PROPOSAL", "KIND_PREPARE", "KIND_COMMIT", "KIND_TIMEOUT", "KIND_ECHO"):
        require(name in k, f"missing {name}")
        lean = "kind" + "".join(p.capitalize() for p in name.split("_")[1:])
        out += [f"/-- `preimage::{name}`. -/", f"def {lean} : UInt8 := {k[name]}", ""]
    for struct, (doc, fields) in STRUCTS.items():
        out += [f"/-- {doc} -/", f"structure {struct} where"]
        out += [f"  {f} : {t}" for f, t in fields]
        out += ["  deriving DecidableEq", ""]
    for fn in ("tmo_preimage", "prop_preimage", "echo_preimage"):
        typ = BUILDERS[fn][2]
        segments = enc[fn]
        out += [f"/-- `preimage::{fn}`. -/",
                f"def {LEAN_NAMES[fn]} (a : {typ}) : List UInt8 :=",
                "  " + " ++\n  ".join(segments + ["[]"]), ""]
    out += ["/-- Every call of `tmo_preimage` in the reducer: the caller and the source of each argument",
            "`(instance, epoch, height, view, hq, load)`. -/",
            "def tmoCallSites : List (String × List String) := ["]
    out += [",\n".join(f'  ("{c}", [' + ", ".join(f'"{a}"' for a in args) + "])" for c, args in link) + "]", ""]
    out += ["end Sumeragi.TmoEncoderProgram", ""]
    return "\n".join(out)


def main(argv=None):
    return common.cli(__doc__, generate, OUTPUT, "compiled tmo_preimage matches reducer MIR", argv)


if __name__ == "__main__":
    raise SystemExit(main())
