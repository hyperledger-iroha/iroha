#!/usr/bin/env python3
"""Check q77 typed payloads against DeepPayload, before hash framing.

Translate the retained width and the order of the quotient and OOD fields
from closed Rust token patterns. The rules start at preflighted values,
including the known coordinate used to expand a compact FRI group. Name
resolution, allocation, standard slice operations and the correspondence
between field values and their polynomial coefficients are trusted. This
is separate from the Norito frame decoder and the hashes themselves.
"""

import argparse
from pathlib import Path
import re
from string import Template

from fastpq_merkle_refinement import FUNCTIONS as MERKLE
from fastpq_schedule_refinement import FUNCTIONS as SCHEDULE
from fastpq_walk_refinement import FUNCTIONS as WALK
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/DeepPayload.lean"
BINDING = "deep_binding.rs"
FIELD = "../field.rs"
PUBLIC = "compact_public_columns.rs"
HASH_AIR = "../gadgets/compact_blake2b_air.rs"
SMT_AIR = "../gadgets/compact_smt_air.rs"
GEOMETRY = "deep_geometry.rs"
PROOF = "deep_proof.rs"
BUFFER = "secret_polynomial.rs"
ROW = "deep_proof/row_values.rs"
FP4 = "GoldilocksFp4V1"

# Cover each call site and encoder, including which prefix of a group
# enters the leaf. The same bodies also occur in the callback checks.
FUNCTIONS = {
    **{k: MERKLE[k] for k in ("preflight", "authenticate", "shape", "hash_leaf",
                               "frame", "canonical")},
    **{k: WALK[k] for k in ("walk", "expand", "arity")},
    "verify": SCHEDULE["verify"],
    "commit": SCHEDULE["ood"],
    "hash": SCHEDULE["hash"],
    "coefficients": (FIELD, "#[must_use] pub const fn coefficients(", FP4, """#[must_use]
pub const fn coefficients(self) -> [u64; 4] {
    self.coefficients
}"""),
    "encode": (FIELD, "#[must_use] pub fn to_le_bytes(", FP4, """#[must_use]
pub fn to_le_bytes(self) -> [u8; 32] {
    let mut bytes = [0_u8; 32];
    for (index, coefficient) in self.coefficients.iter().enumerate() {
        bytes[index * 8..index * 8 + 8].copy_from_slice(&coefficient.to_le_bytes());
    }
    bytes
}"""),
    "allocate": (BUFFER, "pub(super) fn zeroed(", "impl <T: Zeroize + Default> SecretPolynomial<T>",
                 """pub(super) fn zeroed(length: usize) -> Result<Self> {
    let bytes = length
        .checked_mul(core::mem::size_of::<T>())
        .ok_or_else(|| invalid("private polynomial byte count overflow"))?;
    if bytes > isize::MAX as usize {
        return Err(invalid("private polynomial allocation exceeds addressable bytes",));
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(length)
        .map_err(|_| invalid("private polynomial allocation failed"))?;
    values.resize_with(length, T::default);
    Ok(Self { values: Zeroizing::new(values.into_boxed_slice()), })
}"""),
    "buffer": (BUFFER, "impl<T: Zeroize> Deref for SecretPolynomial<T>", None,
               """impl<T: Zeroize> Deref for SecretPolynomial<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.values
    }
}"""),
    "buffer_mut": (BUFFER, "impl<T: Zeroize> DerefMut for SecretPolynomial<T>", None,
                   """impl<T: Zeroize> DerefMut for SecretPolynomial<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.values
    }
}"""),
    "row": (ROW, "impl Deref for RowValues", None, """impl Deref for RowValues {
    type Target = [u64];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}"""),
    "fiber": ("deep_proof/fri_values.rs", "impl Deref for FriValues", None, """impl Deref for FriValues {
    type Target = [Fp4];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Four(values) => values,
            Self::Eight(values) => values,
            Self::Sixteen(values) => values,
        }
    }
}"""),
    "ood": (BINDING, "fn ood_bytes(", None, """fn ood_bytes(
    current: &[F],
    next: &[F],
    quotient: &[F],
) -> Result<super::secret_polynomial::SecretPolynomial<u8>> {
    if current.len() != COMMITTED_COLUMN_COUNT
        || next.len() != COMMITTED_COLUMN_COUNT
        || quotient.len() != 2
        || current
            .iter()
            .chain(next)
            .chain(quotient)
            .any(|v| v.coefficients().iter().any(|&c| c >= MODULUS))
    {
        return Err(BindingError::Shape);
    }
    let mut bytes = super::secret_polynomial::SecretPolynomial::<u8>::zeroed(OOD_VALUES * F::BYTES)
        .map_err(|_| BindingError::Tape)?;
    for (target, value) in bytes
        .as_chunks_mut::<{ F::BYTES }>()
        .0
        .iter_mut()
        .zip($first.iter().chain($second).chain(quotient))
    {
        target.copy_from_slice(&value.to_le_bytes());
    }
    Ok(bytes)
}"""),
}

RULES = Template("""def row := base.array $columns
def quotient : Codec (DeepTables.Pair Extension) :=
  (quartic.pair (quartic.pair quartic)).convert
    $quotient
def ood : Codec (OodAnswers Extension) :=
  ((quartic.array $columns).pair ((quartic.array $columns).pair (quartic.pair quartic))).convert
    $ood
def group (s : QueryPathsAlgebra.Stage) := quartic.array s.arity
def terminal := quartic.array 128

def decoders : DeepReader.Decoders Base Extension :=
  ⟨row.decode,quotient.decode,ood.decode,fun s => (group s).decode,terminal.decode⟩

theorem widths (s : QueryPathsAlgebra.Stage) :
    8*row.count = $row_bytes ∧ 8*quotient.count = 96 ∧ 8*ood.count = $ood_bytes ∧
      8*(group s).count = 32*s.arity ∧ 8*terminal.count = 4096 := by
""")


def sources() -> dict[str, str]:
    """Read the typed payload owners and the dimensions of the committed row."""
    paths = {rule[0] for rule in FUNCTIONS.values()} | {HASH_AIR, SMT_AIR, PUBLIC, GEOMETRY}
    return {path: (SRC / path).read_text(encoding="utf-8") for path in paths}


def permutation(var: str, fields: list[str], order: list[str]) -> str:
    """Project an ordered triple and its inverse into Codec.convert."""
    if sorted(fields) != sorted(order):
        raise ValueError("expected each payload field exactly once")
    packed = ",".join(f"{var}.{field}" for field in order)
    indices = ("1", "2.1", "2.2")
    unpacked = ",".join(f"{var}.{indices[order.index(field)]}" for field in fields)
    return f"(fun {var} => ({packed})) (fun {var} => ⟨{unpacked}⟩) (fun _ => rfl)"


def translate(files: dict[str, str]) -> str:
    """Extract the column count and field permutations before checking all tokens."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern

    def fixed(path: str, key: str, pattern: str, owner: str | None = None) -> None:
        hit = _declaration(code[path], _source_code(pattern), owner, path)
        actual[key] = files[path][hit.start():hit.end()]
        expected[key] = pattern

    def width(path: str, tag: str) -> int:
        hit = _declaration(code[path], tag, None, path)
        end = code[path].index(";", hit.end())
        digits = code[path][hit.end():end].strip()
        if not re.fullmatch(r"[1-9][0-9]{0,5}", digits):
            raise ValueError(f"expected an exact positive width for {tag}")
        fixed(path, tag.split(":")[0].split()[-1], f"{tag} {digits};")
        return int(digits)

    base = width(HASH_AIR, "pub const COLUMN_COUNT: usize =")
    fixed(SMT_AIR, "smt", "pub const COLUMN_COUNT: usize = compact_blake2b_air::COLUMN_COUNT + 4 * 8;")
    public = width(PUBLIC, "pub(super) const PUBLIC_COLUMN_COUNT: usize =")
    fixed(PUBLIC, "retained", "pub(super) const COMMITTED_COLUMN_COUNT: usize = "
          "COLUMN_COUNT - PUBLIC_COLUMN_COUNT;")
    columns = base + 4 * 8 - public
    if columns <= 0:
        raise ValueError("expected positive retained column count")
    fixed(ROW, "row_type", """#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSchema)]
        #[norito_schema(name = "fastpq_prover::deep_compact::RetainedRowValuesV1")]
        pub(in crate::backend) struct RowValues([u64; COMMITTED_COLUMN_COUNT]);""")
    fixed(BINDING, "aliases", "use crate::field::{GOLDILOCKS_MODULUS_V1 as MODULUS, GoldilocksFp4V1 as F};")
    fixed(BINDING, "ood_size", "pub(super) const OOD_VALUES: usize = 2 * COMMITTED_COLUMN_COUNT + 2;")
    fixed(FIELD, "bytes", "pub const BYTES: usize = 32;", FP4)
    fixed(FIELD, "modulus", "pub const GOLDILOCKS_MODULUS_V1: u64 = 0xffff_ffff_0000_0001;")
    fixed(GEOMETRY, "arities", "pub(super) const FRI_ARITIES: [usize; 5] = [16,16,8,8,4];")
    fixed(GEOMETRY, "lengths", "pub(super) const FRI_LENGTHS: [usize; 6] = "
          "[8_388_608,524_288,32_768,4_096,512,128];")
    fixed(PROOF, "terminal", "pub(super) const TERMINAL_VALUES: usize = FRI_LENGTHS[5];")

    copy = r"copy_from_slice\s*\(\s*&\s*pair\s*\.\s*(\w+)\s*\.\s*to_le_bytes"
    names = re.findall(copy, _source_code(actual["authenticate"]))
    fields = {"low": "low", "high": "high", "composition_mask": "mask"}
    if set(names) != fields.keys():
        raise ValueError("expected each payload field exactly once")
    quotient = permutation("p", list(fields.values()), [fields[n] for n in names])
    it = iter(names)
    expected["authenticate"] = re.sub(copy, lambda m: m[0].replace(m[1], next(it)),
                                      expected["authenticate"])
    order = re.search(r"zip\((current|next)\.iter\(\)\.chain\((current|next)\)\.chain\(quotient\)\)",
                      re.sub(r"\s+", "", _source_code(actual["ood"])))
    if not order:
        raise ValueError("expected two OOD rows followed by the quotient halves")
    ood = permutation("o", ["current", "next", "quotient"], [*order.groups(), "quotient"])
    expected["ood"] = Template(expected["ood"]).substitute(first=order[1], second=order[2])
    expected["verify"] = Template(expected["verify"]).substitute(
        first="Row", second="QuotientAndMask", folds=5, terminal=5)
    expected["commit"] = Template(expected["commit"]).substitute(answer=3)
    expected["hash"] = Template(expected["hash"]).substitute(oodtag=5)
    match_rust_tokens(actual, expected, ROOT)
    return RULES.substitute(columns=columns, quotient=quotient, ood=ood,
                            row_bytes=columns * 8, ood_bytes=(2 * columns + 2) * 32)


def check(files: dict[str, str], lean: str) -> None:
    """Match the translated codecs and the byte operations they compose."""
    program = translate(files)
    if lean.count("\ndef row ") != 1 or "\n" + program not in lean:
        raise ValueError("Rust payloads differ from DeepPayload.lean")
    for rule in (
        "def encode (a : A) := label (c.put a)\n",
        "  put b := c.put (pack b)\n  get ws := unpack (c.get ws)",
        "  put x := c.put x.1 ++ other.put x.2\n"
        "  get ws := (c.get (ws.take c.count),other.get (ws.drop c.count))",
        "  put x := (List.ofFn x).flatMap c.put\n"
        "  get ws i := c.get ((ws.drop (i.val*c.count)).take c.count)",
        "def base : Codec Base where\n  count := 1\n  put x := [FieldRealization.repr x]\n"
        "  get ws := (ws.headD 0 : Base)",
        "def quartic : Codec Extension where\n  count := 4\n"
        "  put x := [(limbs x).c0,(limbs x).c1,(limbs x).c2,(limbs x).c3]\n"
        "  get ws := Tapes.fp4 g ws",
    ):
        if lean.count("\n" + rule + "\n") != 1:
            raise ValueError(f"unexpected DeepPayload encoding rule: {rule}")
    sampler = (LEAN.parent.parent / "QuerySampler.lean").read_text(encoding="utf-8")
    if sampler.count("\ndef modulus : Nat := 2^64 - 2^32 + 1\n") != 1:
        raise ValueError("unexpected QuerySampler modulus")
    decoder = LEAN.with_name("DecoderRefinement.lean").read_text(encoding="utf-8")
    for rule in (
        "def little : List UInt8 → Nat\n  | [] => 0\n  | x :: xs => x.toNat + 256 * little xs",
        "def writeLE : Nat → Nat → List UInt8\n  | 0, _ => []\n"
        "  | n+1, w => w.toUInt8 :: writeLE n (w / 256)",
        "def bytesOf (ws : List Nat) : List UInt8 := ws.flatMap (writeLE 8)",
        "def label (ws : List Nat) := little (bytesOf ws)",
    ):
        if decoder.count("\n" + rule + "\n\n") != 1:
            raise ValueError(f"unexpected DecoderRefinement byte rule: {rule}")


def main() -> None:
    """Check the projection or print the concrete codec definitions."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()), end="")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"))
            print("Matched q77 row, quotient, OOD, expanded FRI and terminal payloads.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
