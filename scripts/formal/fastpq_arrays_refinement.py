#!/usr/bin/env python3
"""Match the decoded q77 proof arrays to the Lean opening projection.

The Rust matcher checks whole item tokens with rustc. It keeps the
declarations, canonical field checks, derivation of the initial positions,
and access to each ordered array together. The Lean rules use canonical
typed values, specialize the query count, retained width and domain size,
and preserve the sibling order produced by MultiproofPlan. The Norito
decoder, successful allocation and name resolution are outside this check.
"""

import argparse
from pathlib import Path
import re
from string import Template

from fastpq_merkle_refinement import FUNCTIONS as MERKLE
from fastpq_payload_refinement import HASH_AIR, PUBLIC, SMT_AIR, FUNCTIONS as PAYLOAD
from fastpq_schedule_refinement import FUNCTIONS as SCHEDULE
from fastpq_walk_refinement import FUNCTIONS as WALK
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/ProofArrays.lean"
TRACE = LEAN.with_name("TraceData.lean")
PROOF = "deep_proof.rs"
FIELD = "polynomial_field.rs"
GEOMETRY = "deep_geometry.rs"
QUERY = "../../../fastpq_isi/src/compact_challenge.rs"
ROW = "deep_proof/row_values.rs"

# The opening plan, checks and reads must agree about the ordering.
FUNCTIONS = {
    **{k: MERKLE[k] for k in ("plan", "new", "work", "queries", "preflight",
                               "authenticate", "plans", "release", "exact", "walk", "check")},
    "arity": WALK["arity"],
    "row_slice": PAYLOAD["row"],
    "group_slice": PAYLOAD["fiber"],
    "verify": SCHEDULE["verify"],
    "decode": (PROOF, "pub(super) fn decode(bytes: &[u8], caller_max_bytes: usize, allocation_charges:",
        "DecodedProof", """pub(super) fn decode(
    bytes: &[u8],
    caller_max_bytes: usize,
    allocation_charges: usize,
) -> Result<Self> {
    limit(
        "max_proof_bytes",
        bytes.len(),
        caller_max_bytes.min(MAX_FRAME_BYTES),
    )?;
    let proof: DeepProof = norito::decode_canonical_with_limits(
        bytes,
        decode_limits_with_allocation(bytes.len(), allocation_charges),
    )?;
    if proof.rows.len() != QUERY_COUNT {
        return Err(shape("DEEP proof needs exactly 77 complete retained rows"));
    }
    let positions: Vec<_> = proof.rows.iter().map(|row| row.index as usize).collect();
    let plans = preflight(&proof, &positions)?;
    Ok(Self { proof, plans })
}"""),
    "borrow": (PROOF, "pub(super) fn proof(",
        "DecodedProof", """pub(super) fn proof(&self) -> &DeepProof {
    &self.proof
}"""),
    "canonical": (PROOF, "fn canonical(values:",
        None, """fn canonical(values: &[Fp4], length: usize, context: &'static str) -> Result<()> {
    if values.len() != length {
        return Err(shape("DEEP field vector has another fixed length"));
    }
    for (index, &value) in values.iter().enumerate() {
        value.validate(context, &[index])?;
    }
    Ok(())
}"""),
    "validate_row": (ROW, "pub(super) fn validate(",
        "RowValues", """pub(super) fn validate(&self) -> ProverResult<()> {
    for (column, &value) in self.0.iter().enumerate() {
        value.validate("deep_retained_row", &[column])?;
    }
    Ok(())
}"""),
    "validate": (FIELD, "fn validate(self,",
        "pub trait PolynomialField: IntegerAirField + Eq + sealed::Sealed", """fn validate(self, context: &'static str, indices: &[usize]) -> Result<()> {
    if let Some(coefficient) = self.noncanonical_coefficient() {
        let mut indices = indices.to_vec();
        if Self::COEFFICIENTS > 1 {
            indices.push(coefficient);
        }
        return Err(Error::NonCanonicalGoldilocksElement { context, indices });
    }
    Ok(())
}"""),
}

# Field order and Rust types of each accepted proof vector.
STRUCTS = {
    "DeepProof": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(
    name = "fastpq_prover::backend::deep_proof::DeepProof",
    frame = "fastpq_prover::deep_compact::Sha3MaskedCompositionProofV1"
)]
pub(super) struct DeepProof {
    pub(super) row_root: Digest,
    pub(super) quotient_root: Digest,
    pub(super) fri_roots: Vec<Digest>,
    pub(super) ood: OodAnswers,
    pub(super) rows: Vec<RowOpening>,
    pub(super) quotients: Vec<QuotientMaskOpening>,
    pub(super) row_siblings: Vec<Digest>,
    pub(super) quotient_siblings: Vec<Digest>,
    pub(super) rounds: Vec<FriRound>,
    pub(super) terminal: Vec<Fp4>,
}""",
    "OodAnswers": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(super) struct OodAnswers {
    pub(super) current: Vec<Fp4>,
    pub(super) next: Vec<Fp4>,
    pub(super) quotient: Vec<Fp4>,
}""",
    "RowOpening": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(super) struct RowOpening {
    pub(super) index: u32,
    pub(super) values: RowValues,
}""",
    "QuotientMaskOpening": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(super) struct QuotientMaskOpening {
    pub(super) index: u32,
    pub(super) low: Fp4,
    pub(super) high: Fp4,
    pub(super) composition_mask: Fp4,
}""",
    "FriGroup": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(super) struct FriGroup {
    pub(super) index: u32,
    pub(super) values: FriValues,
}""",
    "FriRound": """#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
pub(super) struct FriRound {
    pub(super) groups: Vec<FriGroup>,
    pub(super) siblings: Vec<Digest>,
}""",
    "DecodedProof": """pub(super) struct DecodedProof {
    proof: DeepProof,
    plans: OpeningPlans,
}""",
}

PROJECTION = Template("""structure RowOpening where
  index : Nat
  values : Fin $columns → Base

structure QuotientMaskOpening where
  index : Nat
  low : Extension
  high : Extension
  mask : Extension

structure FriGroup where
  index : Nat
  values : List Extension

structure FriRound where
  groups : List FriGroup
  siblings : List Nat

structure DeepProof where
  rowRoot : Nat
  pairRoot : Nat
  friRoots : List Nat
  ood : FixedView.OodAnswers Extension
  rows : List RowOpening
  quotients : List QuotientMaskOpening
  rowSiblings : List Nat
  pairSiblings : List Nat
  rounds : List FriRound
  terminal : Fin 128 → Extension

structure Registers where
  row : Digest
  pair : Digest
  last : Digest
  fri : Nat → Digest

abbrev Slot := Nat × Nat

def missing (l : Nat) (js : List Job) : List Slot :=
  js.filterMap fun j => if j.paired then none else some (l,j.index ^^^ 1)

def layout : Nat → Nat → List Nat → List Slot
  | 0, _, _ => []
  | h+1, l, xs =>
    let js := jobs xs
    missing l js ++ layout h (l+1) (indices js)

def positions (d : DeepProof) := d.rows.map RowOpening.index

def round (d : DeepProof) (i : Nat) : FriRound := d.rounds[i]?.getD ⟨[],[]⟩

def groups (d : DeepProof) (i : Nat) := (round d i).groups.map FriGroup.index

def incoming (d : DeepProof) : Nat → List Nat
  | 0 => positions d
  | i+1 => groups d i

def shape (i : Nat) := WalkRefinement.shape[i]?.getD (0,0)

def expected (d : DeepProof) (i : Nat) :=
  QueryPaths.groups (shape i).1 ((incoming d i).map (fun j => (j,())))

def checkRound (d : DeepProof) (i : Nat) : Bool :=
  decide (groups d i = expected d i ∧
    (round d i).siblings.length = (layout (shape i).1.log2 0 (groups d i)).length) &&
    (round d i).groups.all (fun row => row.values.length + 1 == (shape i).2)

def preflight (d : DeepProof) : Bool :=
  decide (d.friRoots.length = 6 ∧ d.rounds.length = 5 ∧ (positions d).length = $count ∧
    (positions d).Pairwise (· < ·) ∧ d.quotients.map QuotientMaskOpening.index = positions d ∧
    d.rowSiblings.length = (layout $depth 0 (positions d)).length ∧
    d.pairSiblings.length = (layout $depth 0 (positions d)).length) &&
    (positions d).all (· < $rows) && (List.range 5).all (checkRound d)

def select {α β γ : Type} [DecidableEq β] (xs : List α) (key : α → β) (f : α → γ)
    (i : β) (fallback : γ) : γ :=
  ((xs.find? (fun x => decide (key x = i))).map f).getD fallback

def install (h : Nat) (xs siblings : List Nat) (regs : Digest) : Digest :=
  fun l i => select ((layout h 0 xs).zip siblings) Prod.fst Prod.snd (l,i) (regs l i)

def input (d : DeepProof) (ctx : Nat) (regs : Registers) (scheduler : TraceCalls.Scheduler) :
    VerifierTrace.Input where
  ctx := ctx
  scheduler := scheduler
  queries := positions d
  row i := select d.rows RowOpening.index RowOpening.values i (fun _ => 0)
  pair i := select d.quotients QuotientMaskOpening.index
    (fun x => ⟨x.low,x.high,x.mask⟩) i ⟨0,0,0⟩
  ood := d.ood
  terminal := d.terminal
  rowRoot := d.rowRoot
  pairRoot := d.pairRoot
  lastRoot := d.friRoots[5]?.getD 0
  rowHash := install $depth (positions d) d.rowSiblings regs.row
  pairHash := install $depth (positions d) d.pairSiblings regs.pair
  lastHash := regs.last
  fri i := {
    indices := groups d i
    payload := fun j => select (round d i).groups FriGroup.index FriGroup.values j []
    digest := install (shape i).1.log2 (groups d i) (round d i).siblings (regs.fri i)
    root := d.friRoots[i]?.getD 0
  }

""")

TRACE_RULES = (
    """def Input.proof (x : Input) : Proof :=
  ⟨x.rowRoot,x.pairRoot,DeepPayload.ood.encode x.ood,
    fun j => if j = 5 then x.lastRoot else (x.fri j).root⟩""",
    """def Input.roots (x : Input) : Bool :=
  decide (x.rowRoot = x.rowHash 23 0 ∧ x.pairRoot = x.pairHash 23 0 ∧
    x.lastRoot = x.lastHash 1 0)""",
    """def frame (s : Stage) (β : Extension) (c : Compressed) : Frame Extension :=
  ⟨(oracle s [] β (fun _ => decide (c.digest s.width.log2 0 = c.root))).toRound,
    c.indices,c.payload⟩""",
    """def frames (x : Input) (a : Scalars) : List (Frame Extension) :=
  [frame s₀ a.β0 (x.fri 0),frame s₁ a.β1 (x.fri 1),frame s₂ a.β2 (x.fri 2),
    frame s₃ a.β3 (x.fri 3),frame s₄ a.β4 (x.fri 4)]""",
    """def trees (qs : List Nat) : Trees where
  row := ⟨p.row,fun i => DeepPayload.row.encode (x.row i),x.rowHash⟩
  quotient := ⟨p.pair,fun i => DeepPayload.quotient.encode (x.pair i),x.pairHash⟩
  last := ⟨p.last,fun _ => DeepPayload.terminal.encode x.terminal,x.lastHash⟩
  fri :=
    let k₀ := qs.map (fun i => (i,value v x a i))
    let k₁ := nextBatch k₀ (frame s₀ a.β0 (x.fri 0))
    let k₂ := nextBatch k₁ (frame s₁ a.β1 (x.fri 1))
    let k₃ := nextBatch k₂ (frame s₂ a.β2 (x.fri 2))
    let k₄ := nextBatch k₃ (frame s₃ a.β3 (x.fri 3))
    fun
    | 0 => branch p s₀ a.β0 (x.fri 0) k₀
    | 1 => branch p s₁ a.β1 (x.fri 1) k₁
    | 2 => branch p s₂ a.β2 (x.fri 2) k₂
    | 3 => branch p s₃ a.β3 (x.fri 3) k₃
    | _ => branch p s₄ a.β4 (x.fri 4) k₄""",
    """def owners (complete : Bool) : Owners where
  plans qs := decide (qs = x.queries)
  geometry := true
  ood := DeepOOD.ood v.m (pub x.ctx) v.g x.ood
  authenticate := x.roots
  chains _ _ _ _ _ := complete""",
)

def sources() -> dict[str, str]:
    """Load every checked owner from the current revision."""
    paths = {f[0] for f in FUNCTIONS.values()} | {
        QUERY, GEOMETRY, HASH_AIR, SMT_AIR, PUBLIC, "../backend.rs"}
    return {path: (SRC / path).read_text(encoding="utf-8") for path in paths}


def translate(files: dict[str, str]) -> str:
    """Specialize preflight, array lookup, and the sibling layout."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern
    expected["verify"] = Template(expected["verify"]).substitute(
        first="Row", second="QuotientAndMask", folds=5, terminal=5)
    expected["new"] = Template(expected["new"]).substitute(sibling=1)

    def fixed(path: str, key: str, pattern: str, owner: str | None = None) -> None:
        hit = _declaration(code[path], _source_code(pattern), owner, path)
        actual[key] = files[path][hit.start():hit.end()]
        expected[key] = pattern

    def number(path: str, tag: str, key: str) -> int:
        hit = _declaration(code[path], tag, None, path)
        raw = code[path][hit.end():code[path].index(";", hit.end())].strip()
        if not re.fullmatch(r"[1-9][0-9_]{0,12}", raw):
            raise ValueError(f"expected a literal {key}")
        fixed(path, key, f"{tag} {raw};")
        return int(raw.replace("_", ""))

    for name, decl in STRUCTS.items():
        fixed(PROOF, name, decl)
    fixed(PROOF, "opening_plans", """pub(super) struct OpeningPlans {
    pub(super) initial: MultiproofPlan,
    pub(super) round_indices: [Vec<usize>; 5],
    pub(super) rounds: [MultiproofPlan; 5],
    pub(super) terminal: MultiproofPlan,
}""")
    fixed(ROW, "row_type", """#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSchema)]
        #[norito_schema(name = "fastpq_prover::deep_compact::RetainedRowValuesV1")]
        pub(in crate::backend) struct RowValues([u64; COMMITTED_COLUMN_COUNT]);""")
    fixed("deep_proof/fri_values.rs", "fiber_type", r"""#[allow(
    clippy::large_enum_variant,
    reason = "fibers are inline fixed-arity values (at most 16 * 32 bytes); boxing the \
              sixteen-value variant would add one heap allocation per opened fiber"
)]
#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSchema)]
#[norito_schema(name = "fastpq_prover::deep_compact::OmittedKnownFriFiberValuesV1")]
pub(in crate::backend) enum FriValues {
    Four([Fp4; 3]),
    Eight([Fp4; 7]),
    Sixteen([Fp4; 15]),
}""")
    fixed(PROOF, "geometry", "pub(super) use super::deep_geometry::{FRI_ARITIES as ARITIES, "
          "LDE_ROWS, QUERY_COUNT};")
    fixed(PROOF, "terminal", "pub(super) const TERMINAL_VALUES: usize = FRI_LENGTHS[5];")
    fixed(PROOF, "leaves", "pub(super) const GROUP_LEAVES: [usize; 5] = "
          "[FRI_LENGTHS[1], FRI_LENGTHS[2], FRI_LENGTHS[3], FRI_LENGTHS[4], FRI_LENGTHS[5],];")
    fixed(GEOMETRY, "count_alias", "pub(super) const QUERY_COUNT: usize = "
          "fastpq_isi::compact_challenge::QUERY_COUNT;")
    count = number(QUERY, "pub const QUERY_COUNT: usize =", "queries_per_proof")
    rows = number(GEOMETRY, "pub(super) const LDE_ROWS: usize =", "rows")
    fixed(GEOMETRY, "arities", "pub(super) const FRI_ARITIES: [usize; 5] = [16,16,8,8,4];")
    fixed(GEOMETRY, "lengths", "pub(super) const FRI_LENGTHS: [usize; 6] = "
          "[8_388_608,524_288,32_768,4_096,512,128];")
    if rows != 2**23:
        raise ValueError("initial domain differs from the first FRI length")
    depth = rows.bit_length() - 1
    expected["plan"] = Template(expected["plan"]).substitute(depth=depth)

    base = number(HASH_AIR, "pub const COLUMN_COUNT: usize =", "hash_width")
    fixed(SMT_AIR, "smt", "pub const COLUMN_COUNT: usize = compact_blake2b_air::COLUMN_COUNT + 4 * 8;")
    public = number(PUBLIC, "pub(super) const PUBLIC_COLUMN_COUNT: usize =", "public_width")
    fixed(PUBLIC, "retained", "pub(super) const COMMITTED_COLUMN_COUNT: usize = "
          "COLUMN_COUNT - PUBLIC_COLUMN_COUNT;")
    fixed("../backend.rs", "modulus", "const GOLDILOCKS_MODULUS: u64 = 0xffff_ffff_0000_0001;")
    fixed(FIELD, "base_check", """fn noncanonical_coefficient(self) -> Option<usize> {
        (self >= GOLDILOCKS_MODULUS).then_some(0)
    }""", "impl PolynomialField for u64")
    fixed(FIELD, "quartic_check", """fn noncanonical_coefficient(self) -> Option<usize> {
        self.coefficients().iter().position(|&value| value >= GOLDILOCKS_MODULUS)
    }""", "impl PolynomialField for GoldilocksFp4V1")
    # Inner documentation comments become #[doc] attributes in the input
    # macro but disappear from its pattern. Remove only the full-line
    # field descriptions in these two declarations on both sides.
    for key in ("opening_plans", "fiber_type"):
        for table in (actual, expected):
            table[key] = re.sub(r"(?m)^[ \t]*///[^\n]*$", "", table[key])
    match_rust_tokens(actual, expected, ROOT)
    columns = base + 4 * 8 - public
    if columns <= 0 or count > rows:
        raise ValueError("inconsistent retained width or query count")
    return PROJECTION.substitute(columns=columns, count=count, rows=rows, depth=depth)


def check(files: dict[str, str], lean: str, trace: str) -> None:
    """Check whole declarations up to the typed callback boundary."""
    rules = translate(files).strip().split("\n\n")
    for program, items in ((lean, rules), (trace, TRACE_RULES)):
        for rule in items:
            header = " ".join(rule.split()[:2])
            if program.count("\n" + header + " ") != 1 or "\n" + rule + "\n\n" not in program:
                raise ValueError(f"q77 array projection differs at {header}")


def main() -> None:
    """Compare with Lean, or print the proposed typed projection."""
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()), end="")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"), TRACE.read_text(encoding="utf-8"))
            print("Matched q77 proof fields, canonicality, opening plans and indexed sibling arrays.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
