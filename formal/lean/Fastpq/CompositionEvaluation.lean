import Fastpq.FieldExtension

/-! Evaluation of the fixed DEEP composition after decoding the field coordinates.
The reference absorbs every shifted term in order. The optimized path uses one
batched interpolation, three weighted sums and one common denominator. -/

-- Rust: crates/fastpq_prover/src/field.rs::fn dot_base(
-- Rust: crates/fastpq_prover/src/field.rs::const DOT_CHUNK_TERMS_V1:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::const TRACE_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::const COMPONENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn interpolate(self, first:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn value_at(self, point:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn value_at(&self, point:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:

namespace Fastpq.CompositionEvaluation
open Lean.Grind
variable {F : Type u} [Field F]

private structure Column (F : Type u) where
  atQuery : F
  current : F
  next : F

private def columns (row current next : Fin 301 → F) : List (Column F) :=
  List.ofFn fun i => ⟨row i, current i, next i⟩

/-- Affine interpolation from the two values recorded at the OOD points. -/
def line (z zNext x first second : F) : F :=
  let slope := (second - first) * (zNext - z)⁻¹
  slope*x + (first - slope*z)

theorem line_endpoints (z zNext first second : F) (distinct : zNext ≠ z) :
    line z zNext z first second = first ∧ line z zNext zNext first second = second := by
  have nz : zNext-z ≠ 0 := by grind only
  have cancel := Field.mul_inv_cancel nz
  simp only [line]
  constructor <;> grind only

private def absorb (lambda : F) (acc : F × F) (v : F) : F × F :=
  (acc.1 + acc.2*v, acc.2*lambda)

private def absorbPair (lambda shift : F) (acc : F × F) (v : F) : F × F :=
  absorb lambda (absorb lambda acc v) (shift*v)

private def absorbColumn (z zNext x lambda inversePair : F) (acc : F × F) (c : Column F) : F × F :=
  absorbPair lambda (x*x) acc ((c.atQuery - line z zNext x c.current c.next) * inversePair)

/-- The unmasked 606-component H_lambda, starting at weight one. The verifier
multiplies this result by lambda before adding the independent mask opening. -/
def relationValue (z zNext x lambda : F) (row current next : Fin 301 → F)
    (queryQuot oodQuot : F × F) : F :=
  let inversePair := ((x-z)*(x-zNext))⁻¹
  let inverseFirst := (x-zNext)*inversePair
  let acc := (columns row current next).foldl (absorbColumn z zNext x lambda inversePair) (0, 1)
  let low := absorbPair lambda x acc ((queryQuot.1 - oodQuot.1)*inverseFirst)
  (absorbPair lambda x low ((queryQuot.2 - oodQuot.2)*inverseFirst)).1

private structure Batch (F : Type u) where
  row : F
  current : F
  next : F
  weight : F

private def start : Batch F := ⟨0,0,0,1⟩

private def batchColumn (lambda : F) (b : Batch F) (c : Column F) : Batch F :=
  ⟨b.row+b.weight*c.atQuery, b.current+b.weight*c.current,
   b.next+b.weight*c.next, b.weight*(lambda*lambda)⟩

/-- Optimized verifier on field values. The weighted row is the field
interpretation of the four base-limb dot products; the current and next sums
and final weight are prepared once by for_challenge. -/
def optimizedValue (z zNext x lambda : F) (row current next : Fin 301 → F)
    (queryQuot oodQuot : F × F) : F :=
  let b := (columns row current next).foldl (batchColumn lambda) start
  let trace := (b.row - line z zNext x b.current b.next)*(1+lambda*(x*x))
  let quotient := (queryQuot.1 + (lambda*lambda)*queryQuot.2) -
    (oodQuot.1 + (lambda*lambda)*oodQuot.2)
  let quotientFactor := b.weight*(1+lambda*x)
  (trace + quotient*quotientFactor*(x-zNext)) * ((x-z)*(x-zNext))⁻¹

private def tracePart (z zNext x lambda inversePair : F) (b : Batch F) : F :=
  (b.row - line z zNext x b.current b.next)*(1+lambda*(x*x))*inversePair

private theorem step (z zNext x lambda k : F) (b : Batch F) (c : Column F) :
    absorbColumn z zNext x lambda k (tracePart z zNext x lambda k b, b.weight) c =
      (tracePart z zNext x lambda k (batchColumn lambda b c), (batchColumn lambda b c).weight) := by
  simp only [absorbColumn, absorbPair, absorb, tracePart, batchColumn, line]
  congr 1 <;> grind only

private theorem trace_batch (z zNext x lambda k : F) (cs : List (Column F)) (b : Batch F) :
    cs.foldl (absorbColumn z zNext x lambda k) (tracePart z zNext x lambda k b, b.weight) =
      let done := cs.foldl (batchColumn lambda) b
      (tracePart z zNext x lambda k done, done.weight) := by
  induction cs generalizing b with
  | nil => rfl
  | cons c cs ih => simp only [List.foldl_cons, step, ih]

/-- The batched query evaluator preserves every one of the reference terms for
any field challenge, including zero. Terms with relative weights lambda^602
through lambda^605 are the two quotient parts and their shifted companions. -/
theorem optimized_eq_reference (z zNext x lambda : F) (row current next : Fin 301 → F)
    (queryQuot oodQuot : F × F) :
    optimizedValue z zNext x lambda row current next queryQuot oodQuot =
      relationValue z zNext x lambda row current next queryQuot oodQuot := by
  let k := ((x-z)*(x-zNext))⁻¹
  have zero : tracePart z zNext x lambda k start = 0 := by
    unfold tracePart line start
    grind only
  have batch := trace_batch z zNext x lambda k (columns row current next) start
  rw [zero, show (start : Batch F).weight = (1:F) from rfl] at batch
  dsimp only [k] at batch
  change _ = (absorbPair _ _ (absorbPair _ _ (List.foldl _ _ _) _) _).1
  rw [batch]
  simp only [optimizedValue, tracePart, absorbPair, absorb]
  grind only

/-- The inverse product supplies both of the actual denominators when the
verifier accepts the query. Collisions with either OOD point are rejected. -/
theorem query_denominators (z zNext x : F) (first : x ≠ z) (second : x ≠ zNext) :
    let inversePair := ((x-z)*(x-zNext))⁻¹
    ((x-z)*(x-zNext))*inversePair = 1 ∧ (x-z)*((x-zNext)*inversePair) = 1 := by
  have nz : (x-z)*(x-zNext) ≠ 0 := by
    intro eq
    rcases Field.of_mul_eq_zero eq with h | h <;> grind only
  have inv := Field.mul_inv_cancel nz
  exact ⟨inv, (Semiring.mul_assoc _ _ _).symm.trans inv⟩



/-- Increasing even powers of the challenge in source-column order. -/
def weighted (lambda : F) (values : Fin 301 → F) : F :=
  (List.ofFn values).foldr (fun v rest => v + (lambda*lambda)*rest) 0

private def series (r : F) (values : List F) : F :=
  values.foldr (fun v rest => v + r*rest) 0

private theorem batch_values (lambda : F) (cs : List (Column F)) (b : Batch F) :
    cs.foldl (batchColumn lambda) b =
      ⟨b.row + b.weight * series (lambda*lambda) (cs.map Column.atQuery),
       b.current + b.weight * series (lambda*lambda) (cs.map Column.current),
       b.next + b.weight * series (lambda*lambda) (cs.map Column.next),
       b.weight * (lambda*lambda)^cs.length⟩ := by
  induction cs generalizing b with
  | nil =>
    cases b
    simp only [List.foldl_nil, List.map_nil, List.length_nil, series, List.foldr_nil,
      Semiring.pow_zero, Semiring.mul_zero, Semiring.add_zero, Semiring.mul_one]
  | cons c cs ih =>
    rw [List.foldl_cons, ih]
    simp only [batchColumn, List.map_cons, series, List.foldr_cons, List.length_cons, Semiring.pow_succ]
    congr 1 <;> grind only

/-- Two absorbs per column advance by a power of lambda squared. -/
theorem evenPowers (lambda : F) (n : Nat) :
    (lambda*lambda)^n = lambda^(2*n) := by
  induction n with
  | zero => simp [Semiring.pow_zero]
  | succ n ih =>
    rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]
    simp [Semiring.pow_succ, Semiring.pow_zero, Semiring.one_mul]

/-- Closed expression for the optimized query. The two quotient halves start
after 602 trace terms; the shared denominator clears both OOD points. -/
theorem optimized_formula (z zNext x lambda : F) (row current next : Fin 301 → F)
    (queryQuot oodQuot : F × F) :
    optimizedValue z zNext x lambda row current next queryQuot oodQuot =
      ((weighted lambda row - line z zNext x (weighted lambda current) (weighted lambda next)) *
        (1+lambda*(x*x)) +
      ((queryQuot.1+(lambda*lambda)*queryQuot.2) - (oodQuot.1+(lambda*lambda)*oodQuot.2)) *
        (lambda^602*(1+lambda*x))*(x-zNext)) * ((x-z)*(x-zNext))⁻¹ := by
  unfold optimizedValue
  rw [batch_values]
  simp only [start, Semiring.one_mul, AddCommMonoid.zero_add, evenPowers,
    columns, List.length_ofFn, List.map_ofFn, weighted, series, Function.comp_def]



section Lanes
open Fastpq.FieldExtension
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable [IsCharP F modulus]

private abbrev Word4 := Coefficients (BitVec 64)
private abbrev Entry := BitVec 64 × Word4

private def interp (v : Word4) (z : F) : F := evaluate (v.map BitVec.toNat) z

/-- One dot_base chunk starts with low = wraps = 0. All 301 terms fit in one
chunk and its reduced value is therefore also the final total. -/
private def lane (p : List Entry) (coord : Word4 → BitVec 64) : Nat :=
  wideDot 0 (p.map (fun e => product e.1 (coord e.2)))

private def exactLane (p : List Entry) (coord : Word4 → BitVec 64) : Nat :=
  (p.map (fun e => e.1.toNat * (coord e.2).toNat)).sum

private theorem lane_formula (p : List Entry) (coord : Word4 → BitVec 64) (bound : p.length ≤ 301) :
    lane p coord = exactLane p coord % modulus := by
  have small : (p.map (fun e => product e.1 (coord e.2))).length ≤ 65535 := by simp; omega
  rw [lane, wide_dot_correct _ _ small]
  simp [exactLane, List.map_map, product, Function.comp_def]

private def limbs (p : List Entry) : Coefficients Nat :=
  ⟨lane p Coefficients.c0, lane p Coefficients.c1, lane p Coefficients.c2, lane p Coefficients.c3⟩

omit [IsCharP F modulus] in
private theorem exactDot (p : List Entry) (z : F) :
    evaluate ⟨exactLane p Coefficients.c0, exactLane p Coefficients.c1,
      exactLane p Coefficients.c2, exactLane p Coefficients.c3⟩ z =
    p.foldr (fun e acc => (e.1.toNat : F)*interp e.2 z + acc) 0 := by
  induction p with
  | nil => simp [exactLane, evaluate, Semiring.natCast_zero, Semiring.zero_mul, Semiring.add_zero]
  | cons e p ih =>
    rw [List.foldr_cons, ← ih]
    simp only [evaluate, exactLane, List.map_cons, List.sum_cons, Semiring.natCast_add,
      Semiring.natCast_mul, interp, Coefficients.map]
    grind only

private theorem dot_value (p : List Entry) (z : F) (bound : p.length ≤ 301) :
    evaluate (limbs p) z = p.foldr (fun e acc => (e.1.toNat : F)*interp e.2 z + acc) 0 := by
  rw [← exactDot]
  simp only [limbs, evaluate, lane_formula _ _ bound, IsCharP.natCast_emod]

private def mulWord (a b : Word4) : Word4 := (mul a b).map (BitVec.ofNat 64)

private theorem wordBack (n : Nat) :
    (BitVec.ofNat 64 (n % modulus)).toNat = n % modulus :=
  Nat.mod_eq_of_lt (Nat.lt_of_lt_of_le (Nat.mod_lt _ (by decide)) (by decide : modulus ≤ 2^64))

private theorem interp_mul (a b : Word4) (z : F) (root : z^4 = 7) :
    interp (mulWord a b) z = interp a z * interp b z := by
  unfold interp mulWord
  rw [← mul_evaluate a b z root]
  congr 1
  rw [mul_correct]
  simp only [Coefficients.map, wordBack]

private def withWeights (step weight : Word4) : List (BitVec 64) → List Entry
  | [] => []
  | v :: xs => (v, weight) :: withWeights step (mulWord weight step) xs

private theorem weights_length (step weight : Word4) (xs : List (BitVec 64)) :
    (withWeights step weight xs).length = xs.length := by
  induction xs generalizing weight with
  | nil => rfl
  | cons a xs ih => simp only [withWeights, List.length_cons, ih]

private theorem weights_dot (step weight : Word4) (xs : List (BitVec 64)) (z : F) (root : z^4 = 7) :
    (withWeights step weight xs).foldr (fun e acc => (e.1.toNat : F)*interp e.2 z + acc) 0 =
      interp weight z * series (interp step z) (xs.map (fun v => (v.toNat : F))) := by
  induction xs generalizing weight with
  | nil => simp [withWeights, series, Semiring.mul_zero]
  | cons a xs ih =>
    simp only [withWeights, List.foldr_cons, ih, interp_mul _ _ z root, List.map_cons, series]
    grind only

/-- The row reconstructed by the four native word dot products. The weights
are generated by repeated CPU extension multiplication, starting at one. -/
def nativeBatchRow (lambda : Coefficients (BitVec 64)) (row : Fin 301 → BitVec 64) : Coefficients Nat :=
  limbs (withWeights (mulWord lambda lambda) ⟨1,0,0,0⟩ (List.ofFn row))

/-- The actual 301-entry carry-accumulating four-limb scan interprets as the
same weighted row used in the algebraic evaluator for every input word. -/
theorem native_row_eq_weighted (lambda : Coefficients (BitVec 64)) (row : Fin 301 → BitVec 64)
    (z : F) (root : z^4 = 7) :
    evaluate (nativeBatchRow lambda row) z =
      weighted (evaluate (lambda.map BitVec.toNat) z) (fun i => (row i).toNat) := by
  let weight : Word4 := ⟨1,0,0,0⟩
  let step := mulWord lambda lambda
  have rows (xs : List (BitVec 64)) (bound : xs.length ≤ 301) :
      evaluate (limbs (withWeights step weight xs)) z =
      series (interp lambda z * interp lambda z) (xs.map (fun v => (v.toNat : F))) := by
    have size : (withWeights step weight xs).length ≤ 301 := by rw [weights_length]; exact bound
    rw [dot_value _ _ size, weights_dot _ _ _ _ root]
    have one : interp weight z = 1 := by
      simp [weight, interp, Coefficients.map, evaluate, Semiring.natCast_zero, Semiring.natCast_one,
        AddCommMonoid.add_zero, Semiring.zero_mul]
    rw [one, Semiring.one_mul, show interp step z = _ from interp_mul lambda lambda z root]
  change evaluate (limbs (withWeights step weight (List.ofFn row))) z = _
  rw [rows _ (by rw [List.length_ofFn]; exact Nat.le_refl _)]
  unfold weighted series
  rw [List.map_ofFn]
  rfl

/-- Evaluation with the source's four word dot products, followed by the common
denominator calculation, equals the 606-term reference on the same row. The
quartic basis element u is independent of the two OOD points z and zNext. -/
theorem native_evaluation_eq_reference (u : F) (root : u^4 = 7)
    (z zNext x : F) (lambda : Coefficients (BitVec 64)) (row : Fin 301 → BitVec 64)
    (current next : Fin 301 → F) (queryQuot oodQuot : F × F) :
    let l := evaluate (lambda.map BitVec.toNat) u
    ((evaluate (nativeBatchRow lambda row) u -
        line z zNext x (weighted l current) (weighted l next)) * (1+l*(x*x)) +
      ((queryQuot.1+(l*l)*queryQuot.2) - (oodQuot.1+(l*l)*oodQuot.2)) *
        (l^602*(1+l*x))*(x-zNext)) * ((x-z)*(x-zNext))⁻¹ =
    relationValue z zNext x l (fun i => (row i).toNat) current next queryQuot oodQuot := by
  intro l
  rw [native_row_eq_weighted lambda row u root, ← optimized_eq_reference, optimized_formula]

end Lanes
end Fastpq.CompositionEvaluation
