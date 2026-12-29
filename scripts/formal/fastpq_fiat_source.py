#!/usr/bin/env python3
"""Extract the locked Fiat Crypto 64-bit field assignments and Lean certificates.

Requires Python 3.11+ and the Cargo registry cache populated by the workspace.
Reads CARGO_HOME (default ~/.cargo). --crate selects the original .crate
archive explicitly. --check is read-only. --write regenerates the Lean module.
The proof generator emits tactics, never proof axioms or sampled inputs.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import io
import os
from pathlib import Path
import re
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
TARGET = ROOT / "formal/lean/tools/FastpqFiatSource.lean"
WIDTH = {"u8": 8, "u64": 64, "u128": 128, "fiat_25519_u1": 8}
OPS = {"+": "add", "-": "sub", "*": "mul", "&": "mask", ">>": "shr", "<<": "shl"}
# (arguments, result type, StrictField specification)
ITEMS = {
    "from_bytes": (["bytes"], "tight", "StrictField.fromBytes (List.ofFn bs)"),
    "relax": (["tight"], "loose", "x"),
    "add": (["tight", "tight"], "loose", "StrictField.add x y"),
    "sub": (["tight", "tight"], "loose", "StrictField.sub x y"),
    "opp": (["tight"], "loose", "StrictField.sub StrictField.zero x"),
    "carry": (["loose"], "tight", "StrictField.carry x"),
    "carry_mul": (["loose", "loose"], "tight", "StrictField.times x y"),
    "carry_square": (["loose"], "tight", "StrictField.sq x"),
}


def archive(path: Path | None = None) -> tuple[str, str]:
    """Read bytes from the checksum-verified tarball, never an unverified checkout."""
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    (crate,) = [p for p in lock["package"] if p["name"] == "fiat-crypto"]
    name = f"fiat-crypto-{crate['version']}"
    if path is None:
        cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
        paths = sorted(cache.glob(f"*/{name}.crate"))
        if not paths:
            raise FileNotFoundError(f"missing {name}.crate in {cache}")
        path = paths[0]
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != crate["checksum"]:
        raise ValueError("fiat-crypto archive differs from Cargo.lock")
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        (entry,) = [e for e in tar if e.name == f"{name}/src/curve25519_64.rs" and e.isfile()]
        source = tar.extractfile(entry).read().decode()
    return source, name


@dataclass(frozen=True)
class Term:
    width: int
    code: str
    proof: str


def expr(source: str, env: dict[str, Term], want: int | None = None) -> Term:
    """Translate a fully parenthesized Fiat expression. Reject every unknown form."""
    s = source.strip()
    if s in env:
        return env[s]
    if re.fullmatch(r"0x[0-9a-f]+|[0-9]+", s):
        w = want or 64
        return Term(w, f"(literal {w} {s})", f"(lit_ok {w} {s} (by decide))")
    if not (s.startswith("(") and s.endswith(")")):
        raise ValueError(f"unsupported Rust operand {s!r}")
    inner = s[1:-1]
    depth = 0
    hits = []
    for i, ch in enumerate(inner):
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif depth == 0 and ch == " ":
            h = re.match(r" (as|[-+*&]|>>|<<) ", inner[i:])
            if h:
                hits.append((i, h[1]))
        if depth < 0:
            raise ValueError("unbalanced expression")
    if depth or len(hits) != 1:
        raise ValueError(f"expected one parenthesized operation in {s!r}")
    i, op = hits[0]
    left = inner[:i]
    right = inner[i + 2 + len(op):]
    if op == "as":
        x = expr(left, env)
        w = WIDTH[right]
        return Term(w, f"(cast {w} {x.code})", f"(cast_ok {w} {x.proof} (by decide))")
    x = expr(left, env, want)
    fn = OPS[op]
    if op in ("<<", ">>"):
        shift = int(right, 0)
        if shift < 0:
            raise ValueError("negative shift")
        checks = " (by decide)" * (2 if op == "<<" else 1)
        return Term(x.width, f"(FiatWord.{fn} {x.code} {shift})",
                    f"({fn}_ok {shift} {x.proof}{checks})")
    y = expr(right, env, x.width)
    if x.width != y.width:
        raise ValueError(f"mixed word widths in {s!r}")
    marker = ("8 " if "0xff " in right else "51 ") if op == "&" else ""
    return Term(x.width, f"(FiatWord.{fn} {x.code} {y.code})",
                f"({fn}_ok {marker}{x.proof} {y.proof} (by decide))")


def body(source: str, name: str, args: list[str], result: str) -> list[str]:
    inputs = ", ".join(f"arg{i}: &fiat_25519_{kind}_field_element"
                       for i, kind in enumerate(args, 1))
    if args == ["bytes"]:
        inputs = "arg1: &[u8; 32]"
    signature = (f"pub const fn fiat_25519_{name}(mut out1: &mut "
                 f"fiat_25519_{result}_field_element, {inputs}) {{\n")
    if source.count(signature) != 1:
        raise ValueError(f"missing or ambiguous {name} signature")
    text, end, _ = source.split(signature)[1].partition("\n}\n")
    if not end or "{" in text or "}" in text:
        raise ValueError(f"unexpected control flow in {name}")
    return [line.strip() for line in text.splitlines()]


def function(source: str, name: str) -> str:
    args, result, spec = ITEMS[name]
    names = "" if args == ["bytes"] else "xy"[:len(args)]
    params = " ".join(names)
    code = [f"def {name} ({params} : StrictField.Limbs) : Option StrictField.Limbs :="]
    bounds = " ".join(f"(h{a} : StrictField.{kind.title()} {a})"
                      for a, kind in zip(names, args))
    proof = [f"theorem {name}_eq {{{params}}} {bounds} :",
             f"    {name} {params} = some ({spec}) := by"]
    env = {}
    if name == "from_bytes":
        code = ["def from_bytes (bs : Fin 32 → UInt8) : Option StrictField.Limbs :="]
        proof = ["theorem from_bytes_eq (bs : Fin 32 → UInt8) :",
                 f"    from_bytes bs = some ({spec}) := by",
                 "  have hi : (bs 31 &&& 127).toNat ≤ 127 := by",
                 "    rw [(SignatureInput.masks _).1]",
                 "    exact Nat.le_of_lt_succ (Nat.mod_lt _ (by decide : 0 < 128))"]
        for i in range(32):
            raw = f"(bs {i})" if i != 31 else "(bs 31 &&& 127)"
            bound = f"(Nat.le_of_lt_succ (show (bs {i}).toNat < 256 from (bs {i}).toNat_lt))"
            env[f"(*IndexConst(arg1).index({i}))"] = Term(
                8, f"(literal 8 {raw}.toNat)", f"(input_ok 8 {bound if i != 31 else 'hi'} (by decide))",
            )
    for i, key in enumerate(names, 1):
        parts = [f"h{key}{k}" for k in range(5)]
        proof.append(f"  obtain ⟨{','.join(parts)}⟩ := h{key}")
        for k, (field, part) in enumerate(zip("abcde", parts)):
            env[f"(*IndexConst(arg{i}).index({k}))"] = Term(
                64, f"(literal 64 {key}.{field})", f"(input_ok 64 {part} (by decide))",
            )
    out = []
    for line in body(source, name, args, result):
        if h := re.fullmatch(r"let (x[0-9]+): (\w+) = (.+);", line):
            ident, kind, text = h.groups()
            if out or ident in env:
                raise ValueError(f"bad assignment order in {line}")
            value = expr(text, env, WIDTH[kind])
            if value.width != WIDTH[kind]:
                raise ValueError(f"wrong width in {line}")
            code.append(f"  let {ident} : Word {value.width} := {value.code}")
            proof.append(f"  have {ident} := {value.proof}")
            env[ident] = Term(value.width, ident, ident)
        elif h := re.fullmatch(r"\*IndexConst\(&mut out1\).index_mut\(([0-4])\) = (x\d+);", line):
            if int(h[1]) != len(out) or env[h[2]].width != 64:
                raise ValueError(f"bad output store in {line}")
            out.append(h[2])
        else:
            raise ValueError(f"unrecognized Rust statement {line!r}")
    if len(out) != 5:
        raise ValueError("expected five outputs")
    code.append("  store " + " ".join(out))
    if name == "from_bytes":
        proof.extend([
            "  have stores := store_ok " + " ".join(out),
            "  refine stores.trans (congrArg some ?_)",
            "  have groups : StrictField.readGroups (List.ofFn bs) =",
            "      ⟨DecoderRefinement.little [bs 0,bs 1,bs 2,bs 3,bs 4,bs 5,bs 6],",
            "       DecoderRefinement.little [bs 7,bs 8,bs 9,bs 10,bs 11,bs 12],",
            "       DecoderRefinement.little [bs 13,bs 14,bs 15,bs 16,bs 17,bs 18,bs 19],",
            "       DecoderRefinement.little [bs 20,bs 21,bs 22,bs 23,bs 24,bs 25],",
            "       DecoderRefinement.little [bs 26,bs 27,bs 28,bs 29,bs 30,bs 31]⟩ := rfl",
            "  have last : DecoderRefinement.little [bs 26,bs 27,bs 28,bs 29,bs 30,bs 31 &&& 127] =",
            "      DecoderRefinement.little [bs 26,bs 27,bs 28,bs 29,bs 30,bs 31] % 2^47 :=",
            "    StrictField.sign_mask [bs 26,bs 27,bs 28,bs 29,bs 30] (bs 31) rfl",
            "  simp only [StrictField.fromBytes,groups,",
            "    StrictField.unpack,← last]",
            "  simp only [StrictField.B,",
            "    DecoderRefinement.little,StrictField.Limbs.mk.injEq]",
            "  omega",
        ])
    else:
        proof.append("  exact store_ok " + " ".join(out))
    return "\n".join([*code, "", *proof])


def generate(source: str, crate: str) -> str:
    if source.count("pub type fiat_25519_u1 = u8;") != 1:
        raise ValueError("unexpected Fiat carry type")
    header = f"""import FastpqFiatWord

/-! Generated by scripts/formal/fastpq_fiat_source.py from
{crate}/src/curve25519_64.rs.
SHA-256 {hashlib.sha256(source.encode()).hexdigest()}
Each let in the Rust arithmetic kernels has a matching expression
and range certificate. The five stores occur in source order.
TODO: verify source parsing and 32-bit code paths. -/

namespace Fastpq.Security.FiatSource
open FiatWord
set_option maxHeartbeats 3500000
set_option maxRecDepth 8192"""
    return "\n\n".join([header, *(function(source, name) for name in ITEMS),
                         "end Fastpq.Security.FiatSource\n"])


OUTPUT = ROOT / "formal/lean/tools/FastpqFiatOutput.lean"


def signed_expr(text: str) -> str:
    """Lower the fully parenthesized signed helper subset used at serialization."""
    if re.fullmatch(r"arg[123]|x[123]|0x0", text):
        return text
    if text == "(!(!arg1))":
        return "(255 - (255 - arg1))"
    if text == "(!x2)":
        return "(0xffffffffffffffff - x2)"
    if not (text.startswith("(") and text.endswith(")")):
        raise ValueError(f"unsupported signed operand {text}")
    inner = text[1:-1]
    depth = 0
    parts = []
    for k, ch in enumerate(inner):
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif not depth and ch == " ":
            op = re.match(r" (as|[-+&|]|>>) ", inner[k:])
            if op:
                parts.append((k, op[1]))
    if len(parts) != 1 or depth:
        raise ValueError(f"unsupported signed expression {text}")
    k, operator = parts[0]
    x = signed_expr(inner[:k])
    rhs = inner[k + len(operator) + 2:]
    if operator == "as":
        ty = {"i128": "s 128", "i64": "s 64", "fiat_25519_i1": "s 8",
              "fiat_25519_i2": "s 8", "fiat_25519_u1": "u 8", "u64": "u 64"}[rhs]
        return f"({ty} {x})"
    if operator == ">>":
        return f"({x} / 2^{int(rhs)})"
    if operator == "&" and rhs in ("0x7ffffffffffff", "(0x7ffffffffffff as i128)",
                                    "(0xffffffffffffffff as i128)"):
        bits = 64 if "0xffff" in rhs else 51
        return f"(u {bits} {x})"
    op = {"&": "&&&", "|": "|||", "+": "+", "-": "-"}[operator]
    return f"({x} {op} {signed_expr(rhs)})"


def helper(source: str, name: str) -> str:
    """The casts of the two carry helpers and the constant-time mask selector."""
    cmov = name == "cmovznz_u64"
    second = "" if cmov else "out2: &mut fiat_25519_u1, "
    start = (f"pub const fn fiat_25519_{name}(out1: &mut u64, {second}"
             "arg1: fiat_25519_u1, arg2: u64, arg3: u64) {\n")
    if source.count(start) != 1:
        raise ValueError(f"missing or ambiguous helper {name}")
    types = {
        "cmovznz_u64": ["fiat_25519_u1", "u64", "u64"],
        "subborrowx_u51": ["i64", "fiat_25519_i1", "u64"],
        "addcarryx_u51": ["u64", "u64", "fiat_25519_u1"],
    }[name]
    lines = [s.strip() for s in source.split(start)[1].split("\n}\n")[0].splitlines()]
    if len(lines) != 3 + (1 if cmov else 2):
        raise ValueError(f"unexpected body in {name}")
    code = [f"\ndef {name} (arg1 arg2 arg3 : Nat) : {'Nat' if cmov else 'Nat × Nat'} :="]
    for i, ty in enumerate(types, 1):
        m = re.fullmatch(f"let x{i}: {ty} = (.+);", lines[i-1])
        if not m:
            raise ValueError(f"unexpected local in {name}")
        term = signed_expr(m[1])
        if cmov and i == 2:
            term += ".toNat"
        code.append(f"  let x{i} := {term}")
    outputs = []
    for i, line in enumerate(lines[3:], 1):
        m = re.fullmatch(rf"\*out{i} = (.+);", line)
        if not m:
            raise ValueError(f"unexpected output in {name}")
        outputs.append(signed_expr(m[1]))
    if cmov:
        code.append(f"  {outputs[0]}")
    else:
        code.append(f"  ({outputs[0]}.toNat,{outputs[1]}.toNat)")
    model = {"cmovznz_u64": "cmov", "subborrowx_u51": "subborrow", "addcarryx_u51": "addcarry"}[name]
    code.extend(["", f"theorem {name}_eq (b x y : Nat) : {name} b x y = {model} b x y := rfl"])
    return "\n".join(code)


def output_module(source: str) -> str:
    """Recognize the borrow and add-back chains, then lower each byte expression."""
    start = ("pub const fn fiat_25519_to_bytes(mut out1: &mut [u8; 32], "
             "arg1: &fiat_25519_tight_field_element) {\n")
    if source.count(start) != 1:
        raise ValueError("missing or ambiguous to_bytes signature")
    lines = [s.strip() for s in source.split(start)[1].split("\n}\n")[0].splitlines()]
    code = ["""import FastpqFiatNormalize

/-! Generated from the locked curve25519_64.rs by fastpq_fiat_source.py.
The prefix consists of five subtract-with-borrow calls, one conditional
mask, and five add-with-carry calls. The remaining shifts and narrowings
emit 32 bytes. -/

namespace Fastpq.Security.FiatOutput
open StrictField (Limbs B Digits Tight)
open FiatWord FiatNormalize
open NoritoProof (Bytes)
set_option maxHeartbeats 4500000
set_option maxRecDepth 16384"""]

    for alias in ("i1", "i2"):
        if source.count(f"pub type fiat_25519_{alias} = i8;") != 1:
            raise ValueError("unexpected signed carry type")
    for helper_name in ("subborrowx_u51", "addcarryx_u51", "cmovznz_u64"):
        code.append(helper(source, helper_name))

    def expect(statement: str) -> None:
        if lines.pop(0) != statement:
            raise ValueError(f"unrecognized to_bytes schedule, expected {statement}")

    for subtract in (True, False):
        fun = "subtract" if subtract else "restore"
        if subtract:
            code.append("\ndef subtract (x : Limbs) : Limbs × Nat :=")
            proof = ["theorem subtract_eq {x} (h : Tight x) : subtract x = StrictField.subtractPrime x := by"]
        else:
            expect("let mut x11: u64 = 0;")
            expect("fiat_25519_cmovznz_u64(&mut x11, x10, (0x0 as u64), 0xffffffffffffffff);")
            code.extend(["\ndef restore (x : Limbs) (bit : Nat) : Limbs :=",
                         "  let x11 := cmovznz_u64 bit 0 0xffffffffffffffff"])
            proof = ["""theorem restore_eq {x bit} (h : Digits x) (hb : bit ≤ 1) :
    restore x bit = (StrictField.addBack x bit).1 := by
  have lo : StrictField.masked bit (B-19) < B := by
    rw [(StrictField.mask_eq hb).1]; unfold B; omega
  have hi : StrictField.masked bit (B-1) < B := by
    rw [(StrictField.mask_eq hb).2]; unfold B; omega"""]
        proof.append("  obtain ⟨a,b,c,d,e⟩ := h")
        bit = "(by decide : 0 ≤ 1)"
        for i, key in enumerate("abcde"):
            n = (1 if subtract else 12) + i*2
            expect(f"let mut x{n}: u64 = 0;")
            expect(f"let mut x{n+1}: fiat_25519_u1 = 0;")
            incoming = f"x{n-1}" if i else "0x0"
            low = "0x7ffffffffffed" if not i else "0x7ffffffffffff"
            previous = f"p{i-1}.2" if i else "0"
            source_arg = f"(*IndexConst(arg1).index({i}))" if subtract else f"x{1+2*i}"
            rhs = low if subtract else f"(x11 & {low})"
            op = "subborrow" if subtract else "addcarry"
            expect(f"fiat_25519_{op}x_u51(&mut x{n}, &mut x{n+1}, {incoming}, {source_arg}, {rhs});")
            k = "(B-19)" if not i else "(B-1)"
            arg = k if subtract else f"(x11 &&& {k})"
            code.append(f"  let p{i} := {op}x_u51 {previous} x.{key} {arg}")
            if subtract:
                limit = "(.inl rfl)" if not i else "(.inr rfl)"
                proof.append(f"  have s{i} := (safe_sub {bit} {key} {limit}).2.2.2.2.2")
                if i < 4:
                    proof.append(f"  have h{i} := (StrictField.borrow_step {bit} {key} {limit}).2.1")
            else:
                limit = "hi" if i else "lo"
                proof.append(f"  have s{i} := (safe_add {bit} {key} {limit}).1")
                if i < 4:
                    proof.append(f"  have h{i} := (StrictField.addCarry_ok {bit} {key} {limit}).2.1")
            bit = f"h{i}"
        limbs = "⟨p0.1,p1.1,p2.1,p3.1,p4.1⟩"
        code.append(f"  ({limbs},p4.2)" if subtract else f"  {limbs}")
        defs = ("StrictField.subtractPrime,subborrowx_u51_eq" if subtract else
                "StrictField.addBack,addcarryx_u51_eq,cmovznz_u64_eq,cmov_eq hb")
        proof.append(f"  simp only [{fun},{defs},s0,s1,s2,s3,s4]")
        code.extend(["", *proof])
    code.append("""
def serialize (x : Limbs) : Option Bytes :=""")
    proof = ["""theorem serialize_eq {x} (h : Digits x) :
    serialize x = some (DecoderRefinement.writeLE 32 (StrictField.eval x)) := by
  obtain ⟨a,b,c,d,e⟩ := h"""]
    env = {f"x{12+2*i}": Term(
        64, f"(literal 64 x.{key})",
        f"(input_ok 64 (show x.{key} ≤ B-1 from Nat.le_sub_one_of_lt {key}) (by decide))",
    ) for i, key in enumerate("abcde")}
    out = []
    for line in lines:
        if h := re.fullmatch(r"let (x[0-9]+): (\w+) = (.+);", line):
            ident, kind, text = h.groups()
            value = expr(text, env, WIDTH[kind])
            if value.width != WIDTH[kind] or out or ident in env:
                raise ValueError(f"bad byte assignment {line}")
            code.append(f"  let {ident} : Word {value.width} := {value.code}")
            proof.append(f"  have {ident} := {value.proof}")
            env[ident] = Term(value.width, ident, ident)
        elif h := re.fullmatch(r"\*IndexConst\(&mut out1\).index_mut\((\d+)\) = (x\d+);", line):
            if int(h[1]) != len(out) or env[h[2]].width != 8:
                raise ValueError(f"bad byte store {line}")
            out.append(h[2])
        else:
            raise ValueError(f"unsupported byte operation {line}")
    if len(out) != 32:
        raise ValueError("expected 32 output bytes")
    code.append("  emit [" + ",".join(out) + "]")
    previous = "empty"
    for i, key in enumerate(reversed(out)):
        proof.append(f"  have w{i} := FiatNormalize.next {key} {previous}")
        previous = f"w{i}"
    proof.extend(["  refine (emitted w31).trans (congrArg (fun n => some (DecoderRefinement.writeLE 32 n)) ?_)",
                  "  simp only [StrictField.eval,B] at *", "  omega"])
    code.extend(["", *proof, """
def to_bytes (x : Limbs) :=
  let z := subtract x
  serialize (restore z.1 z.2)

theorem to_bytes_eq {x} (h : Tight x) :
    to_bytes x = some (StrictField.toBytes x) := by
  obtain ⟨small,bit,_⟩ := StrictField.subtractPrime_ok h
  obtain ⟨digits,eq⟩ := StrictField.normalized h
  rw [to_bytes,subtract_eq h,restore_eq small bit]
  change serialize (StrictField.normalize x) = _
  rw [serialize_eq digits,eq,StrictField.toBytes_eq h]

end Fastpq.Security.FiatOutput
"""])
    return "\n".join(code)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--crate", type=Path, help="path to the locked fiat-crypto .crate")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="check the generated proof source")
    mode.add_argument("--write", action="store_true", help="regenerate FastpqFiatSource.lean and FastpqFiatOutput.lean")
    args = parser.parse_args()
    rust, name = archive(args.crate)
    text = generate(rust, name)
    encoded = output_module(rust)
    if args.write:
        OUTPUT.write_text(encoded)
    elif OUTPUT.read_bytes() != encoded.encode():
        parser.error(f"{OUTPUT.name} differs from the locked source")
    if args.write:
        TARGET.write_text(text)
    elif TARGET.read_bytes() != text.encode():
        parser.error(f"{TARGET.name} differs from the locked source")
    print(f"{len(ITEMS)+1} kernels, 3 serialization helpers, {5*len(ITEMS)+32} array stores")


if __name__ == "__main__":
    main()
