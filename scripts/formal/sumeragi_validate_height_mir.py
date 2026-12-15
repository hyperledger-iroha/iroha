"""Lower the pinned normal MIR of height, chain and layout validation.

Interpret the acyclic control flow, resolving field numbers from named Rust
layouts. Checked constant expressions and the frame-size function carry an
upper bound so their overflow assertions can be discharged during extraction.
"""

import argparse
import re
from dataclasses import dataclass
from pathlib import Path

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
import sumeragi_reducer_mir as mirlib
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledValidateHeightProgram.lean"
DA = "crates/iroha_sumeragi/src/availability.rs"
RESULT = "std::result::Result<(), ConfigError>"
WIDTH = {"u16": 16, "u32": 32, "u64": 64, "usize": 64}
REG = r"(_\d+)"
BRANCH = re.compile(r"switchInt\((?:move|copy) (_\d+)\) -> \[(.+)\];")
CALL = re.compile(r"(_\d+) = (.+)\(([^()]*)\) -> \[return: (bb\d+), unwind continue\];")
ERRORS = {
    "ConfigError::BlockTimeAbovePayloadRetry": ".blockTime",
    "ConfigError::PayloadRetryIntervalZero": ".zeroRetry",
    "ConfigError::MaxBlockBytesAboveTransport": ".transport",
    "ConfigError::PayloadAboveAvailabilityLimit": ".payload",
    "availability::LayoutError::InvalidLayout": ".layout",
}
NAMES = {
    "HeightConfig": {"epoch": ("Box", "layout"), "params": ("ChainParams", "chain")},
    "EpochConfig": {"da_layout": ("DataAvailabilityLayout", "")},
    "ChainParams": {"block_time": ("u64", "blockTime"), "payload_retry_interval": ("u64", "retry"),
                    "max_block_bytes": ("u32", "maxBlock")},
    "DataAvailabilityLayout": {"chunk_size_bytes": ("u32", "row"), "data_shards": ("u16", "data"),
                               "parity_shards": ("u16", "parity"), "max_payload_size_bytes": ("u64", "payload"),
                               "max_chunk_count": ("u32", "chunks")},
}


def require(ok, text):
    if not ok:
        raise Unsupported(f"unsupported height validation MIR: {text}")


def item(mir, header, runtime=False):
    hits = []
    start = mir.find(header + "\n")
    while start >= 0:
        if (not start or mir[start - 1] == "\n") and not (
                runtime and mir[:start].endswith("// MIR FOR CTFE\n")):
            hits.append(start)
        start = mir.find(header + "\n", start + len(header))
    require(len(hits) == 1, header)
    start = hits[0]
    end = mir.find("\n}", start + len(header))
    require(end >= 0, header)
    return mir[start:end + 2]


def graph(body):
    require(" (cleanup): {" not in body, "unexpected cleanup block")
    declarations, sep, _ = body.partition("    bb0: {")
    require(sep, "entry")
    for row in declarations.splitlines()[1:]:
        row = row.strip()
        require(not row or re.fullmatch(r"let (?:mut )?_\d+: .+;|debug \w+ => .+;|scope \d+ \{|\}", row), row)
    return blocks(body)


@dataclass(frozen=True)
class Number:
    code: str
    high: int
    typ: str


def literal(n, typ):
    require(typ in WIDTH and 0 <= n < 2**WIDTH[typ], (n, typ))
    return Number(str(n), n, typ)


CONSTANTS = {
    "pacemaker::FRAME_OVERHEAD": "FRAME_OVERHEAD",
    **{"types::" + n: n for n in ("MAX_COMMITTEE_SIZE", "MAX_PUBLIC_KEY_LEN")},
    "types::control_witness::MAX_CONTROL_WITNESS_BYTES": "MAX_CONTROL_WITNESS_BYTES",
    "availability::artifact::MAX_AVAILABILITY_FRAME_BYTES": "MAX_AVAILABILITY_FRAME_BYTES",
    **{"types::signatures::" + n: n for n in (
        "ML_DSA_SIGNATURE_LEN", "MAX_ML_DSA_SIGNATURES", "MAX_SIGNATURE_BUNDLE_BYTES",
    )},
    **{"availability::" + n: n for n in ("MAX_DA_CHUNK_SIZE_BYTES", "MAX_DA_DATA_SHARDS",
        "MAX_DA_PARITY_SHARDS", "MAX_DA_PAYLOAD_SIZE_BYTES", "MAX_DA_PAYLOAD_SIZE",
        "MAX_DA_ENCODED_PAYLOAD_BYTES", "MAX_DA_CHUNK_COUNT")},
}


class Frame:
    def __init__(self, mir):
        self.mir = mir
        self.constants = {}
        self.resolving = set()

    def constant(self, key):
        if key not in self.constants:
            require(key in CONSTANTS and key not in self.resolving, key)
            self.resolving.add(key)
            pattern = r"^const " + CONSTANTS[key] + r": (u16|u32|u64|usize) = (.*)$"
            hits = list(re.finditer(pattern, self.mir, re.M))
            require(len(hits) == 1, key)
            typ, definition = hits[0].groups()
            if definition == "{":
                value = self.evaluate(item(self.mir, hits[0][0]), {})
            else:
                require(definition.endswith(";"), definition)
                value = self.operand(definition[:-1], {})
            require(value.typ == typ and value.code.isdigit(), key)
            self.constants[key] = value
            self.resolving.remove(key)
        return self.constants[key]

    def operand(self, text, env):
        m = re.fullmatch(r"(?:copy|move) (_\d+)", text)
        if m and m[1] in env and isinstance(env[m[1]], Number):
            return env[m[1]]
        m = re.fullmatch(r"const (\d+)_(u16|u32|u64|usize)", text)
        if m:
            return literal(int(m[1]), m[2])
        if text.startswith("const "):
            return self.constant(text[6:])
        raise Unsupported(text)

    def evaluate(self, body, env):
        cfg, seen, bb = graph(body), set(), "bb0"
        while bb not in seen and bb in cfg:
            seen.add(bb)
            rows = cfg[bb]
            for row in rows[:-1]:
                if re.fullmatch(r"Storage(?:Live|Dead)\(_\d+\);", row):
                    continue
                m = re.fullmatch(REG + r" = (.+);", row)
                require(m, row)
                dst, expr = m.groups()
                calc = re.fullmatch(r"(Add|Mul)WithOverflow\((.+), (.+)\)", expr)
                cast = re.fullmatch(r"(.+) as (u64|u32|usize) \(IntToInt\)", expr)
                field = re.fullmatch(r"move \((_%s)\.0: (u32|u64|usize)\)" % r"\d+", expr)
                if calc:
                    op, lhs, rhs = calc.groups()
                    a, b = self.operand(lhs, env), self.operand(rhs, env)
                    require(a.typ == b.typ, row)
                    char = "+" if op == "Add" else "*"
                    high = a.high + b.high if op == "Add" else a.high * b.high
                    code = str(high) if a.code.isdigit() and b.code.isdigit() else f"({a.code} {char} {b.code})"
                    env[dst] = (Number(code, high, a.typ), char, a, b)
                elif cast:
                    v = self.operand(cast[1], env)
                    require(v.high < 2**WIDTH[cast[2]], row)
                    env[dst] = Number(v.code, v.high, cast[2])
                elif field:
                    v = env.get(field[1])
                    require(isinstance(v, tuple) and v[0].typ == field[2] and v[0].high < 2**WIDTH[field[2]], row)
                    env[dst] = v[0]
                else:
                    env[dst] = self.operand(expr, env)
            end = rows[-1]
            if end == "return;":
                require(seen == cfg.keys() and isinstance(env.get("_0"), Number), end)
                return env["_0"]
            chk = re.fullmatch(r'assert\(!move \((_' + r'\d+)\.1: bool\), "attempt to compute `\{\} ([+*]) \{\}`, which would overflow", (.+), (.+)\) -> \[success: (bb\d+), unwind continue\];', end)
            require(chk, end)
            calc = env.get(chk[1])
            require(isinstance(calc, tuple) and calc[1:] == (chk[2], self.operand(chk[3], env), self.operand(chk[4], env))
                    and calc[0].high < 2**WIDTH[calc[0].typ], end)
            bb = chk[5]
        raise Unsupported("cycle or missing arithmetic block " + bb)


@dataclass(frozen=True)
class Val:
    kind: str
    code: str


def subcall(name, args, kinds, result):
    require([a.kind for a in args] == kinds, (name, args))
    return Val(result, "(" + " ".join([name, *(a.code for a in args)]) + ")")


class Program:
    def __init__(self, mir):
        self.mir = mir
        self.frame = Frame(mir)
        self.projections = {}
        # EpochConfig is Copy and has no named aggregate in reducer MIR.
        code = mask_rust_comments(rust_item("crates/iroha_sumeragi/src/types.rs::struct EpochConfig")[2]).strip()
        enum = re.fullmatch(r"pub struct EpochConfig\s*\{((?:\s*pub \w+: [\w:]+,)+\s*)\}", code)
        require(enum, "EpochConfig declaration")
        epoch = re.findall(r"pub (\w+):", enum[1])
        encoding = mask_rust_comments(rust_item(DA + "::enum PayloadEncoding")[2]).strip()
        require(re.fullmatch(r"pub enum PayloadEncoding\s*\{\s*ReedSolomon16,\s*\}", encoding),
                "layout identity requires the single RS16 encoding")
        for owner, members in NAMES.items():
            layout = {n: i for i, n in enumerate(epoch)} if owner == "EpochConfig" else fields(mir, owner)
            # The plan adapter encodes even the chain fields not read by validation.
            if owner == "ChainParams":
                require(set(layout) == set(members) | {"e_max", "a_max", "epoch_length"}, owner)
            if owner == "DataAvailabilityLayout":
                require(set(layout) == set(members) | {"encoding"}, owner)
            for field, value in members.items():
                require(field in layout, owner + "." + field)
                self.projections[owner, layout[field]] = value
        self.ranges = {}

    def place(self, expr, env):
        if expr in env:
            return env[expr]
        deref = re.fullmatch(r"\(\*(_\d+)\)", expr)
        if deref and deref[1] in env:
            val = env[deref[1]]
            if val.kind == "ptr":
                return Val("EpochConfig", val.code)
            return val
        project = re.fullmatch(r"\((.+)\.(\d+): (.+)\)", expr)
        if project:
            owner = self.place(project[1], env)
            typ, name = self.projections.get((owner.kind, int(project[2])), (None, None))
            native = {"Box": "std::boxed::Box<types::EpochConfig>", "ChainParams": "types::ChainParams",
                      "DataAvailabilityLayout": "availability::DataAvailabilityLayout"}.get(typ, typ)
            require(native == project[3], expr)
            path = owner.code + "." + name if name else owner.code
            return Val(typ, path + ".toNat" if typ in WIDTH else path)
        raise Unsupported(expr)

    def expr(self, expr, env):
        if expr in ERRORS:
            return Val("error", ERRORS[expr])
        if expr in ("const true", "const false"):
            return Val("bool", expr[6:])
        if expr == "const ()":
            return Val("unit", "()")
        if expr.startswith("const availability::DataAvailabilityLayout::validate::promoted["):
            key = expr[6:]
            require(key in self.ranges, expr)
            return self.ranges[key]
        cast = re.fullmatch(r"(copy|move) (_\d+) as (u64|usize) \(IntToInt\)", expr)
        if cast:
            v = self.place(cast[2], env)
            require(v.kind in WIDTH and WIDTH[v.kind] <= WIDTH[cast[3]], expr)
            return Val(cast[3], v.code)
        unique = re.fullmatch(r"copy \((_%s)\.0: std::ptr::Unique<types::EpochConfig>\) as \*const types::EpochConfig \(BoxDerefTransmute\)" % r"\d+", expr)
        if unique:
            v = self.place(unique[1], env)
            require(v.kind == "Box", expr)
            return Val("ptr", v.code)
        ptr = re.fullmatch(r"copy (_\d+) as (\*const \(\)|usize) \((PtrToPtr|Transmute)\)", expr)
        if ptr:
            v = self.place(ptr[1], env)
            out = {("ptr", "*const ()", "PtrToPtr"): "erased", ("erased", "usize", "Transmute"): "address"}
            require((v.kind, ptr[2], ptr[3]) in out, expr)
            return Val(out[v.kind, ptr[2], ptr[3]], v.code)
        if expr == "Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize)":
            return Val("mask", "align-1")
        op = re.fullmatch(r"(Eq|Ne|Gt|Ge|Lt|Le|BitAnd)\((.+), (.+)\)", expr)
        if op:
            name, a, b = op[1], self.expr(op[2], env), self.expr(op[3], env)
            if name == "BitAnd" and (a.kind, b.kind) == ("address", "mask"):
                return Val("alignmentBits", a.code)
            if name == "Eq" and a.kind in ("alignmentBits", "address") and b == Val("usize", "0"):
                return Val("aligned" if a.kind == "alignmentBits" else "null", a.code)
            if name == "BitAnd" and a.kind == "null" and b == Val("bool", "true"):
                return a
            require(a.kind == b.kind and a.kind in WIDTH and name != "BitAnd", expr)
            sign = {"Eq": "=", "Ne": "≠", "Gt": ">", "Ge": "≥", "Lt": "<", "Le": "≤"}[name]
            return Val("bool", f"({a.code} {sign} {b.code})")
        not_ = re.fullmatch(r"Not\((.+)\)", expr)
        if not_:
            v = self.expr(not_[1], env)
            require(v.kind == "null", expr)
            return Val("nonnull", v.code)
        tag = re.fullmatch(r"discriminant\((_%s)\)" % r"\d+", expr)
        if tag:
            v = self.place(tag[1], env)
            require(v.kind.startswith("flow:"), expr)
            return Val("tag:" + v.kind[5:], tag[1])
        adt = re.fullmatch(r"std::result::Result::<\(\), (ConfigError|availability::LayoutError)>::(Err|Ok)\((.+)\)", expr)
        if adt:
            v = self.expr(adt[3], env)
            require(v.kind == ("error" if adt[2] == "Err" else "unit"), expr)
            return Val("result:unit", (".error " if adt[2] == "Err" else ".ok ") + v.code)
        arg = re.fullmatch(r"(?:copy |move |no_retag copy |&)(.+)", expr)
        if arg:
            down = re.fullmatch(r"\(\((_%s) as (Break|Continue)\)\.0: (.+)\)" % r"\d+", arg[1])
            if down:
                native = {"Break": "std::result::Result<std::convert::Infallible, api::ConfigError>",
                          "Continue": "iroha_primitives::erasure::rs16::compact::CompactShape"}
                v = env.get((down[1], down[2]))
                require(v and (down[3] == native[down[2]] or down[2] == "Break" and
                        down[3] == "std::result::Result<std::convert::Infallible, availability::LayoutError>"), expr)
                return v
            return self.place(arg[1], env)
        if expr.startswith("const "):
            v = self.frame.operand(expr, {})
            return Val(v.typ, v.code)
        raise Unsupported(expr)

    def call(self, name, raw, env):
        if name == "std::result::Result::<(), availability::LayoutError>::map_err::<ConfigError, fn(availability::LayoutError) -> ConfigError {ConfigError::AvailabilityLayout}>":
            val, sep, mapper = raw.partition(", ")
            arg = self.expr(val, env)
            require(sep and mapper == "ConfigError::AvailabilityLayout" and arg.kind == "result:unit", raw)
            # LayoutError::InvalidLayout is represented by the nested ConfigError tag .layout.
            return arg
        args = [self.expr(t, env) for t in raw.split(", ")]
        if name in ("validate_height_parts", "validate_chain", "DataAvailabilityLayout::validate",
                    "DataAvailabilityLayout::codec_shape", "minimum_transport_frame_bytes"):
            lean, inputs, out = {
                "validate_height_parts": ("parts", ["EpochConfig", "ChainParams", "u64"], "result:unit"),
                "validate_chain": ("chain", ["ChainParams", "u64"], "result:unit"),
                "DataAvailabilityLayout::validate": ("layout", ["DataAvailabilityLayout"], "result:unit"),
                "DataAvailabilityLayout::codec_shape": ("codecShape", ["DataAvailabilityLayout", "u64"], "result:shape"),
                "minimum_transport_frame_bytes": ("minimumFrame", ["u32"], "u64"),
            }[name]
            return subcall(lean, args, inputs, out)
        if name in ("CompactShape::chunk_count", "CompactShape::encoded_bytes"):
            require(len(args) == 1 and args[0].kind == "shape", raw)
            return Val("usize", args[0].code + (".chunks" if name.endswith("chunk_count") else ".encoded"))
        rng = re.fullmatch(r"std::ops::RangeInclusive::<(u16|u32|u64)>::(contains::<\1>|new)", name)
        if rng:
            require(len(args) == 2, raw)
            a, b = args
            ty = rng[1]
            if rng[2] == "new":
                require(a.kind == b.kind == ty, name)
                return Val("range:" + ty, f"({a.code}, {b.code})")
            require(a.kind == "range:" + ty and b.kind == ty, raw)
            return Val("bool", f"(within {a.code} {b.code})")
        kinds = [v.kind for v in args]
        if name == "core::num::<impl u32>::is_multiple_of" and kinds == ["u32", "u32"]:
            require(args[1].code.isdigit() and int(args[1].code) > 0, raw)
            return Val("bool", f"({args[0].code} % {args[1].code} = 0)")
        if name == "<u64 as From<u32>>::from" and kinds == ["u32"]:
            return Val("u64", args[0].code)
        if name == "core::num::<impl u32>::checked_add" and kinds == ["u32", "u32"]:
            return Val("checkedU32", f"({args[0].code} + {args[1].code} ≥ 2^32)")
        if name == "std::option::Option::<u32>::is_none" and kinds == ["checkedU32"]:
            return Val("bool", args[0].code)
        branch = {"<std::result::Result<(), ConfigError> as Try>::branch": "unit",
                  "<std::result::Result<CompactShape, availability::LayoutError> as Try>::branch": "shape"}
        if name in branch and kinds == ["result:" + branch[name]]:
            return Val("flow:" + branch[name], args[0].code)
        residual = re.fullmatch(r"<std::result::Result<\(\), (ConfigError|availability::LayoutError)> as FromResidual<std::result::Result<Infallible, \1>>>::from_residual", name)
        if residual and kinds == ["error"]:
            return Val("result:unit", ".error " + args[0].code)
        raise Unsupported("height validator call: " + name)

    def lower(self, body, inputs, result):
        cfg = graph(body)
        seen = set()
        def walk(bb, env, path):
            require(bb in cfg and bb not in path, bb)
            seen.add(bb)
            path = path | {bb}
            rows = cfg[bb]
            for row in rows[:-1]:
                m = re.fullmatch(REG + r" = (.+);", row)
                require(m, row)
                env[m[1]] = self.expr(m[2], env)
            end = rows[-1]
            if end == "return;":
                v = env.get("_0")
                require(v and v.kind == result, end)
                return v.code
            jump = re.fullmatch(r"goto -> (bb\d+);", end)
            if jump:
                return walk(jump[1], env, path)
            call = CALL.fullmatch(end)
            if call:
                env[call[1]] = self.call(call[2], call[3], env)
                return walk(call[4], env, path)
            alignment = re.fullmatch(r'assert\(copy (_\d+), "misaligned pointer dereference: address must be a multiple of \{\} but is \{\}", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy (_\d+)\) -> \[success: (bb\d+), unwind unreachable\];', end)
            nonnull = re.fullmatch(r'assert\(copy (_\d+), "null reference produced"\) -> \[success: (bb\d+), unwind unreachable\];', end)
            if alignment:
                a, b = env.get(alignment[1]), env.get(alignment[2])
                require(a and b and (a.kind,b.kind) == ("aligned","address") and a.code == b.code, end)
                return walk(alignment[3], env, path)
            if nonnull:
                require(env.get(nonnull[1]) and env[nonnull[1]].kind == "nonnull", end)
                return walk(nonnull[2], env, path)
            sw = BRANCH.fullmatch(end)
            require(sw, end)
            arms = {}
            for s in sw[2].split(", "):
                key, sep, dest = s.partition(": ")
                require(sep and key not in arms, end)
                arms[key] = dest
            v = self.place(sw[1], env)
            if v.kind == "bool":
                require(arms.keys() == {"0", "otherwise"}, end)
                yes = walk(arms["otherwise"], env.copy(), path)
                no = walk(arms["0"], env.copy(), path)
                return f"if {v.code} then\n{indent(yes)}\nelse\n{indent(no)}"
            require(v.kind.startswith("tag:") and arms.keys() == {"0", "1", "otherwise"} and
                    cfg.get(arms["otherwise"]) == ["unreachable;"], end)
            seen.add(arms["otherwise"])
            ty = v.kind[4:]
            success = "shape" if ty == "shape" else "_"
            yes = walk(arms["0"], {**env, (v.code, "Continue"): Val(ty, success)}, path)
            no = walk(arms["1"], {**env, (v.code, "Break"): Val("error", "err")}, path)
            return f"match {env[v.code].code} with\n| .ok {success} =>\n{indent(yes)}\n| .error err =>\n{indent(no)}"
        out = walk("bb0", inputs, set())
        require(seen == cfg.keys(), f"uninterpreted blocks: {cfg.keys()-seen}")
        return out


def indent(text):
    return "\n".join("  " + line for line in text.splitlines())


def generate(mir):
    p = Program(mir)
    minimum = item(mir, "fn minimum_transport_frame_bytes(_1: u32) -> u64 {", runtime=True)
    minimum_expr = p.frame.evaluate(minimum, {"_1": Number("size", 2**32-1, "u32")})
    require(minimum_expr.typ == "u64", "minimum frame return")
    for m in re.finditer(r"^const availability::<impl at crates/iroha_sumeragi/src/availability.rs:\d+:\d+: \d+:\d+>::validate::promoted\[(\d+)\]: &std::ops::RangeInclusive<(u16|u32|u64)> = \{$", mir, re.M):
        key, ty = f"availability::DataAvailabilityLayout::validate::promoted[{m[1]}]", m[2]
        require(key not in p.ranges, key)
        p.ranges[key] = Val("range:" + ty, p.lower(item(mir, m[0]), {}, "range:" + ty))
    layout_body = method(mir, DA, "validate", "(_1: &DataAvailabilityLayout) -> std::result::Result<(), availability::LayoutError>")
    layout = p.lower(layout_body, {"_1": Val("DataAvailabilityLayout", "l")}, "result:unit")
    def function(name, signature, inputs):
        body = item(mir, "fn " + name + signature + " -> " + RESULT + " {")
        return p.lower(body, {f"_{i}": Val(*v) for i, v in enumerate(inputs, 1)}, "result:unit")
    chain = function("validate_chain", "(_1: &ChainParams, _2: u64)", [("ChainParams","c"),("u64","budget")])
    parts = function("validate_height_parts", "(_1: &EpochConfig, _2: &ChainParams, _3: u64)",
                     [("EpochConfig","l"),("ChainParams","c"),("u64","budget")])
    height = function("validate_height", "(_1: &HeightConfig, _2: u64)", [("HeightConfig","h"),("u64","budget.toNat")])
    return PRELUDE + f"""
def minimumFrame (size : Nat) : Nat := {minimum_expr.code}

def layout (l : Layout) : Except Error Unit :=
{indent(layout)}

def chain (c : Chain) (budget : Nat) : Except Error Unit :=
{indent(chain)}

def parts (l : Layout) (c : Chain) (budget : Nat) : Except Error Unit :=
{indent(parts)}

def run (h : Fields) (budget : UInt64) : Except Error Unit :=
{indent(height)}

""" + ADAPTER


ADAPTER = """def word (n : Nat) : Nat → UInt64
  | 0 => UInt64.ofNat n
  | i+1 => word (n / 2^64) i

/-- Fields represented by the two model identities on the projected node. -/
def fields (c : AppliedNotice.Config) : Fields :=
  let p := word c.params
  let l := word c.epoch.layout
  ⟨⟨(l 0).toUInt32,(l 1).toUInt16,(l 2).toUInt16,l 3,(l 4).toUInt32⟩,
    ⟨p 0,p 1,p 2,p 3,(p 4).toUInt32,p 5⟩⟩

def validateHeight (c : AppliedNotice.Config) (budget : UInt64) : Bool :=
  (run (fields c) budget).isOk

def valid (c : AppliedNotice.Config) : Bool := validateHeight c (2^64-1)

end Sumeragi.CompiledValidateHeight
"""


PRELUDE = """import Sumeragi.AppliedNotice

/-! Generated from the reducer MIR. The CompactShape geometry below is the
specified external codec_shape, chunk_count and encoded_bytes interface on
the 64-bit target. Box dereferences take their well-formed normal edges. -/
namespace Sumeragi.CompiledValidateHeight

structure Chain where
  blockTime : UInt64
  retry : UInt64
  execution : UInt64
  applyTime : UInt64
  maxBlock : UInt32
  epochLength : UInt64
  deriving DecidableEq, Repr

structure Layout where
  row : UInt32
  data : UInt16
  parity : UInt16
  payload : UInt64
  chunks : UInt32
  deriving DecidableEq, Repr

structure Fields where
  layout : Layout
  chain : Chain
  deriving DecidableEq, Repr

inductive Error where
  | blockTime | zeroRetry | transport | layout | payload
  deriving DecidableEq, Repr

structure Shape where
  chunks : Nat
  encoded : Nat
  deriving Repr

abbrev within (range : Nat × Nat) (n : Nat) := range.1 ≤ n ∧ n ≤ range.2

/-- External compact RS16 geometry, in bytes, on the 64-bit emitter target.
These are mathematical products with the constructor's checked-size boundary. -/
def codecShape (l : Layout) (payload : Nat) : Except Error Shape := Id.run do
  let k := l.data.toNat
  let m := l.parity.toNat
  let row := l.row.toNat
  let width := k + m
  let cap := k * row
  if payload = 0 || payload ≥ 2^64 || k = 0 || m = 0 || width ≥ 2^16 ||
      row < 2 || row % 2 != 0 || cap ≥ 2^64 then return .error .layout
  let full := (payload - 1) / cap
  let tail := 2 * (1 + (payload - full * cap - 1) / (2*k))
  let chunks := (full + 1) * width
  let encoded := (full * row + tail) * width
  if max (max chunks encoded) (k * (m + 3)) ≥ 2^64 then return .error .layout
  return .ok ⟨chunks,encoded⟩
"""


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mir", type=Path, help="read retained MIR in place of compiling")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--refresh", action="store_true")
    args = parser.parse_args(argv)
    source = generate(args.mir.read_text() if args.mir else mirlib.compile_mir())
    if args.refresh:
        OUTPUT.write_text(source)
    elif not OUTPUT.is_file() or OUTPUT.read_text() != source:
        raise SystemExit("CompiledValidateHeightProgram.lean differs from reducer MIR")
    else:
        print("Height validation matches the reducer MIR.")


if __name__ == "__main__":
    main()
