#!/usr/bin/env python3
"""Compare the q77 composition owners with the typed verifier trace.

Each source rule is a closed rustc token pattern. The retained width
determines the Lean vector lengths and the first quotient exponent. The
kernel checks the equivalence of the resulting evaluator and the native
four-word dot product to the 606-term reference. These rules assume
preflighted field values, successful allocation, ordinary slice semantics
and the indicated name resolution.
"""

import argparse
from pathlib import Path
import re
from string import Template

from fastpq_payload_refinement import HASH_AIR, PUBLIC, SMT_AIR
from fastpq_schedule_refinement import FUNCTIONS as SCHEDULE
from fastpq_walk_refinement import FUNCTIONS as WALK
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/CompositionEvaluation.lean"
TRACE = LEAN.parent / "Security/TraceData.lean"
COMPOSITION = "deep_composition.rs"
FIELD = "../field.rs"
FUNCTIONS = {
    "verify": SCHEDULE["verify"],
    "walk": WALK["walk"],
    "check": WALK["check"],
    "points": (COMPOSITION, "pub(super) fn new(z:", "OodPair", """pub(super) fn new(z: F, trace_root: u64) -> Result<Self> {
    z.validate("deep_ood_point", &[])?;
    trace_root.validate("deep_trace_root", &[])?;
    if z.coefficients()[1..].iter().all(|&word| word == 0) {
        return Err(shape("DEEP OOD point must be outside the base field"));
    }
    if trace_root.power(TRACE_ROWS) != 1 || trace_root.power(TRACE_ROWS / 2) == 1 {
        return Err(shape("DEEP trace root must have exact order 65536"));
    }
    let next = z.mul_base(trace_root);
    let inverse_span = next
        .sub(z)
        .inverse()
        .ok_or_else(|| shape("DEEP OOD interpolation points must be distinct"))?;
    Ok(Self {
        points: [z, next],
        inverse_span,
    })
}"""),
    "get": (COMPOSITION, "pub(super) fn points(", "OodPair", """pub(super) fn points(self) -> [F; 2] {
    self.points
}"""),
    "interpolate": (COMPOSITION, "pub(super) fn interpolate(", "OodPair", """pub(super) fn interpolate(self, first: F, second: F) -> Result<OodInterpolation> {
    first.validate("deep_ood_interpolation", &[0])?;
    second.validate("deep_ood_interpolation", &[1])?;
    let slope = second.sub(first).mul(self.inverse_span);
    Ok(OodInterpolation {
        constant: first.sub(slope.mul(self.points[0])),
        slope,
    })
}"""),
    "prepare": (COMPOSITION, "pub(super) fn new(points:", "DeepComposition", """pub(super) fn new(
    points: OodPair,
    trace_current: &[F],
    trace_next: &[F],
    quotient_ood: &[F],
) -> Result<Self> {
    if trace_current.len() != TRACE_COLUMNS
        || trace_next.len() != TRACE_COLUMNS
        || quotient_ood.len() != 2
    {
        return Err(shape(
            "DEEP OOD answers require two 301-column rows and two quotient halves",
        ));
    }
    for (row, values) in [trace_current, trace_next].into_iter().enumerate() {
        for (column, &value) in values.iter().enumerate() {
            value.validate("deep_ood_trace_answers", &[row, column])?;
        }
    }
    for (part, &value) in quotient_ood.iter().enumerate() {
        value.validate("deep_ood_quotient_answers", &[part])?;
    }
    let trace = trace_current
        .iter()
        .zip(trace_next)
        .map(|(&first, &second)| [first, second])
        .collect();
    Ok(Self {
        points,
        trace,
        quotient_ood: [quotient_ood[0], quotient_ood[1]],
    })
}"""),
    "challenge": (COMPOSITION, "pub(super) fn for_challenge(", "DeepComposition", """pub(super) fn for_challenge(&self, lambda: F) -> Result<QueryComposition> {
    lambda.validate("deep_composition_challenge", &[])?;
    let lambda_squared = lambda.mul(lambda);
    let mut weight = F::ONE;
    let mut answers = [F::ZERO; 2];
    let mut weights = [[0; TRACE_COLUMNS]; 4];
    for (column, &[first, second]) in self.trace.iter().enumerate() {
        for (lane, word) in weights.iter_mut().zip(weight.coefficients()) {
            lane[column] = word;
        }
        answers[0] = answers[0].add(weight.mul(first));
        answers[1] = answers[1].add(weight.mul(second));
        weight = weight.mul(lambda_squared);
    }
    Ok(QueryComposition {
        points: self.points.points(),
        weights,
        interpolation: self.points.interpolate(answers[0], answers[1])?,
        lambda,
        lambda_squared,
        quotient_weight: weight,
        quotient_ood: self.quotient_ood[0].add(lambda_squared.mul(self.quotient_ood[1])),
    })
}"""),
    "query": (COMPOSITION, "pub(super) fn base_value_at(", "QueryComposition", """pub(super) fn base_value_at(&self, point: u64, trace: &[u64], quotient: &[F]) -> Result<F> {
    if trace.len() != TRACE_COLUMNS || quotient.len() != 2 {
        return Err(shape(
            "DEEP evaluation requires 301 trace values and two quotient halves",
        ));
    }
    point.validate("deep_evaluation_point", &[])?;
    for (column, &value) in trace.iter().enumerate() {
        value.validate("deep_trace_opening", &[column])?;
    }
    for (part, &value) in quotient.iter().enumerate() {
        value.validate("deep_quotient_opening", &[part])?;
    }
    let row = F::new(self.weights.each_ref().map(|lane| dot_base(trace, lane)))
        .expect("base-field dot products are canonical");
    let interpolated = self
        .interpolation
        .slope
        .mul_base(point)
        .add(self.interpolation.constant);
    let trace_factor = F::ONE.add(self.lambda.mul_base(mul_base(point, point)));
    let trace_numerator = row.sub(interpolated).mul(trace_factor);

    let x = F::embed_base(point);
    let second_factor = x.sub(self.points[1]);
    let inverse = x
        .sub(self.points[0])
        .mul(second_factor)
        .inverse()
        .ok_or_else(|| shape("DEEP evaluation point coincides with an OOD point"))?;
    let quotient_value = quotient[0].add(self.lambda_squared.mul(quotient[1]));
    let quotient_factor = self
        .quotient_weight
        .mul(F::ONE.add(self.lambda.mul_base(point)));
    let quotient_numerator = quotient_value.sub(self.quotient_ood).mul(quotient_factor);
    Ok(trace_numerator
        .add(quotient_numerator.mul(second_factor))
        .mul(inverse))
}"""),
    "ood": ("deep_geometry.rs", "pub(super) fn check_ood(", "DeepGeometry", """pub(super) fn check_ood(
    &self,
    relation: &CompactTransferAir,
    alphas: &[F],
    z: F,
    current: &[F],
    next: &[F],
    quotient: &[F],
) -> Result<DeepComposition> {
    let relation = SealedView::new(relation);
    let schema = relation.schema();
    if schema.trace_rows != TRACE_ROWS
        || schema.width != 342
        || schema.constraints != CONSTRAINTS
        || alphas.len() != CONSTRAINTS
    {
        return Err(shape(
            "DEEP OOD check requires the complete fixed transfer relation",
        ));
    }
    for (index, &alpha) in alphas.iter().enumerate() {
        alpha.validate("deep_ood_alpha", &[index])?;
    }
    let points = OodPair::new(z, self.trace_generator)?;
    let composition = DeepComposition::new(points, current, next, quotient)?;
    let (current, next) = self.public_columns.reconstruct_pair_at(z, current, next)?;
    let residues = relation.evaluate(z, &current, &next)?;
    if residues.len() != CONSTRAINTS {
        return Err(shape(
            "DEEP reference AIR returned an incomplete numerator vector",
        ));
    }
    let numerator = residues
        .into_iter()
        .zip(alphas)
        .fold(F::ZERO, |sum, (residue, &alpha)| {
            sum.add(residue.mul(alpha))
        });
    let z_to_n = z.power(TRACE_ROWS as u64);
    let quotient_at_z = quotient[0].add(z_to_n.mul(quotient[1]));
    if numerator != z_to_n.sub(F::ONE).mul(quotient_at_z) {
        return Err(shape(
            "DEEP out-of-domain AIR quotient identity does not hold",
        ));
    }
    Ok(composition)
}"""),
    "point": ("../backend.rs", "pub fn point(self, index:", "FriDomain", """pub fn point(self, index: usize) -> u64 {
    mul_mod(
        self.offset,
        field_pow(
            self.generator,
            u64::try_from(index).expect("FRI domain index fits u64"),
        ),
    )
}"""),
    "dot": (FIELD, "pub(crate) fn dot_base(", None, """pub(crate) fn dot_base(left: &[u64], right: &[u64]) -> u64 {
    debug_assert_eq!(left.len(), right.len());
    let mut total = 0;
    for (left, right) in left
        .chunks(DOT_CHUNK_TERMS_V1)
        .zip(right.chunks(DOT_CHUNK_TERMS_V1))
    {
        let mut low = 0_u128;
        let mut wraps = 0_u64;
        for (&left, &right) in left.iter().zip(right) {
            let (sum, wrapped) = low.overflowing_add(u128::from(left) * u128::from(right));
            low = sum;
            wraps += u64::from(wrapped);
        }
        total = add_canonical(total, sub_canonical(reduce_wide(low), wraps << 32));
    }
    total
}"""),
}

# One declaration per rule. A changed body must be reviewed in full.
RULES = (
    """private def columns (row current next : Fin $width → F) : List (Column F) :=
  List.ofFn fun i => ⟨row i, current i, next i⟩""",
    """def line (z zNext x first second : F) : F :=
  let slope := (second - first) * (zNext - z)⁻¹
  slope*x + (first - slope*z)""",
    """private def absorb (lambda : F) (acc : F × F) (v : F) : F × F :=
  (acc.1 + acc.2*v, acc.2*lambda)""",
    """private def absorbPair (lambda shift : F) (acc : F × F) (v : F) : F × F :=
  absorb lambda (absorb lambda acc v) (shift*v)""",
    """private def absorbColumn (z zNext x lambda inversePair : F) (acc : F × F) (c : Column F) : F × F :=
  absorbPair lambda (x*x) acc ((c.atQuery - line z zNext x c.current c.next) * inversePair)""",
    """def relationValue (z zNext x lambda : F) (row current next : Fin $width → F)
    (queryQuot oodQuot : F × F) : F :=
  let inversePair := ((x-z)*(x-zNext))⁻¹
  let inverseFirst := (x-zNext)*inversePair
  let acc := (columns row current next).foldl (absorbColumn z zNext x lambda inversePair) (0, 1)
  let low := absorbPair lambda x acc ((queryQuot.1 - oodQuot.1)*inverseFirst)
  (absorbPair lambda x low ((queryQuot.2 - oodQuot.2)*inverseFirst)).1""",
    """private def start : Batch F := ⟨0,0,0,1⟩""",
    """private def batchColumn (lambda : F) (b : Batch F) (c : Column F) : Batch F :=
  ⟨b.row+b.weight*c.atQuery, b.current+b.weight*c.current,
   b.next+b.weight*c.next, b.weight*(lambda*lambda)⟩""",
    """def optimizedValue (z zNext x lambda : F) (row current next : Fin $width → F)
    (queryQuot oodQuot : F × F) : F :=
  let b := (columns row current next).foldl (batchColumn lambda) start
  let trace := (b.row - line z zNext x b.current b.next)*(1+lambda*(x*x))
  let quotient := (queryQuot.1 + (lambda*lambda)*queryQuot.2) -
    (oodQuot.1 + (lambda*lambda)*oodQuot.2)
  let quotientFactor := b.weight*(1+lambda*x)
  (trace + quotient*quotientFactor*(x-zNext)) * ((x-z)*(x-zNext))⁻¹""",
    """def weighted (lambda : F) (values : Fin $width → F) : F :=
  (List.ofFn values).foldr (fun v rest => v + (lambda*lambda)*rest) 0""",
    """private def lane (p : List Entry) (coord : Word4 → BitVec 64) : Nat :=
  wideDot 0 (p.map (fun e => product e.1 (coord e.2)))""",
    """private def limbs (p : List Entry) : Coefficients Nat :=
  ⟨lane p Coefficients.c0, lane p Coefficients.c1, lane p Coefficients.c2, lane p Coefficients.c3⟩""",
    """private def mulWord (a b : Word4) : Word4 := (mul a b).map (BitVec.ofNat 64)""",
    """private def withWeights (step weight : Word4) : List (BitVec 64) → List Entry
  | [] => []
  | v :: xs => (v, weight) :: withWeights step (mulWord weight step) xs""",
    """def nativeBatchRow (lambda : Coefficients (BitVec 64)) (row : Fin $width → BitVec 64) : Coefficients Nat :=
  limbs (withWeights (mulWord lambda lambda) ⟨1,0,0,0⟩ (List.ofFn row))""",
    """theorem native_evaluation_eq_reference (u : F) (root : u^4 = 7)
    (z zNext x : F) (lambda : Coefficients (BitVec 64)) (row : Fin $width → BitVec 64)
    (current next : Fin $width → F) (queryQuot oodQuot : F × F) :
    let l := evaluate (lambda.map BitVec.toNat) u
    ((evaluate (nativeBatchRow lambda row) u -
        line z zNext x (weighted l current) (weighted l next)) * (1+l*(x*x)) +
      ((queryQuot.1+(l*l)*queryQuot.2) - (oodQuot.1+(l*l)*oodQuot.2)) *
        (l^$exponent*(1+l*x))*(x-zNext)) * ((x-z)*(x-zNext))⁻¹ =
    relationValue z zNext x l (fun i => (row i).toNat) current next queryQuot oodQuot := by
  intro l
  rw [native_row_eq_weighted lambda row u root, ← optimized_eq_reference, optimized_formula]""",
)

TRACE_RULE = """def value (i : Nat) : Extension :=
  let pair := x.pair i
  let next := v.m.apply (rotation : Base) * a.z
  let point := (DeepVerifier.start v.m).position i
  let atPoint := CompositionEvaluation.optimizedValue a.z next point a.lam
    (fun j => v.m.apply (x.row i j)) x.ood.current x.ood.next (pair.low,pair.high) x.ood.quotient
  atPoint * a.lam + pair.mask"""


def sources() -> dict[str, str]:
    """Read the Rust owners, including the three source column counts."""
    paths = {f[0] for f in FUNCTIONS.values()} | {HASH_AIR, SMT_AIR, PUBLIC}
    return {path: (SRC / path).read_text(encoding="utf-8") for path in paths}


def translate(files: dict[str, str]) -> tuple[str, ...]:
    """Check the closed Rust programs and instantiate both Lean evaluators."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern
    expected["verify"] = Template(expected["verify"]).substitute(
        first="Row", second="QuotientAndMask", folds=5, terminal=5)

    def fixed(path: str, key: str, pattern: str) -> None:
        hit = _declaration(code[path], pattern, None, path)
        actual[key] = files[path][hit.start():hit.end()]
        expected[key] = pattern

    def count(path: str, tag: str, key: str) -> int:
        hit = _declaration(code[path], tag, None, path)
        literal = code[path][hit.end():code[path].index(";", hit.end())].strip()
        if not re.fullmatch(r"[1-9][0-9]{0,4}", literal):
            raise ValueError(f"unexpected {key} width")
        fixed(path, key, f"{tag} {literal};")
        return int(literal)

    base = count(HASH_AIR, "pub const COLUMN_COUNT: usize =", "base")
    fixed(SMT_AIR, "smt", "pub const COLUMN_COUNT: usize = compact_blake2b_air::COLUMN_COUNT + 4 * 8;")
    public = count(PUBLIC, "pub(super) const PUBLIC_COLUMN_COUNT: usize =", "public")
    fixed(PUBLIC, "retained", "pub(super) const COMMITTED_COLUMN_COUNT: usize = "
          "COLUMN_COUNT - PUBLIC_COLUMN_COUNT;")
    fixed(COMPOSITION, "columns", "pub(super) const TRACE_COLUMNS: usize = "
          "super::compact_public_columns::COMMITTED_COLUMN_COUNT;")
    fixed(COMPOSITION, "terms", "pub(super) const COMPONENTS: usize = 2 * TRACE_COLUMNS + 4;")
    fixed(COMPOSITION, "rows", "const TRACE_ROWS: u64 = 65_536;")
    fixed(FIELD, "chunk", "const DOT_CHUNK_TERMS_V1: usize = 1 << 16;")
    match_rust_tokens(actual, expected, ROOT)
    width = base + 4 * 8 - public
    if not 0 < width < 2**16:
        raise ValueError("expected a nonempty retained row fitting one dot product chunk")
    return tuple(Template(rule).substitute(width=width, exponent=2*width) for rule in RULES)


def check(files: dict[str, str], lean: str, trace: str) -> None:
    """Match complete Lean declarations, including the caller's mask addition."""
    for program, rules in ((lean, translate(files)), (trace, (TRACE_RULE,))):
        for rule in rules:
            header = rule.partition(" (")[0].partition(" :")[0]
            if program.count("\n" + header + " ") != 1 or "\n" + rule + "\n\n" not in program:
                raise ValueError(f"composition projection differs at {header}")


def main() -> None:
    """Validate the current checkout or print the selected Lean equations."""
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(*translate(sources()), TRACE_RULE, sep="\n\n")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"), TRACE.read_text(encoding="utf-8"))
            print("Matched the q77 OOD interpolation, four-limb dot product, quotient and mask.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
