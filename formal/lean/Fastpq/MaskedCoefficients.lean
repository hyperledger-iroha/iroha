import Fastpq.CompositionView

/-! Construct the coefficient inputs to the fixed-view proof from the original private
trace polynomials and each exact quotient split. The 301 source columns have N
coefficients. A short low quotient is zero-padded through degree N−1. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/quotient_pair_masking.rs::fn apply(&self, quotient:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:

namespace Fastpq.MaskedCoefficients
open Lean.Grind Fastpq.FixedView Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
open Fastpq.CompositionPolynomial (add eval_add length_add)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type v} [Field B] [Field K]

/-- The raw trace coefficients and the quotient split for every choice of trace pads.
Bounds count coefficients, including any high zeroes. -/
structure Inputs (B : Type u) (K : Type v) where
  trace : Columns B
  split : Pads B → List K × List K
  extent : ∀ j, (trace j).length = 65536
  low : ∀ r, (split r).1.length ≤ 65536
  high : ∀ r, (split r).2.length ≤ 65731

private def neg (cs : List K) : List K := cs.map (-·)

private theorem lengthNeg (cs : List K) : (neg cs).length = cs.length := List.length_map _

private theorem evalNeg (cs : List K) (x : K) : evaluate (neg cs) x = -evaluate cs x := by
  induction cs with
  | nil => simp only [neg, List.map_nil, evaluate]; grind
  | cons a cs ih =>
    change -a + x*evaluate (neg cs) x = -(a+x*evaluate cs x)
    rw [ih]
    grind

private theorem zeroPad (n : Nat) (x : K) : evaluate (List.replicate n (0 : K)) x = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => simp only [List.replicate_succ, evaluate, ih, Semiring.mul_zero, Semiring.add_zero]

/-- Subtract the pad from the first coefficients and copy the same pad above the
original row extent. The stored scalar operations are interpreted in the opening field. -/
def maskedColumn (m : Map B K) (trace : Columns B) (r : Pads B) (j : Fin 301) : List K :=
  let pad := (List.ofFn (r j)).map m.apply
  add ((trace j).map m.apply) (neg pad) ++ pad

theorem maskedColumn_length (m : Map B K) (trace : Columns B) (r : Pads B) (j : Fin 301)
    (extent : (trace j).length = 65536) : (maskedColumn m trace r j).length = 65698 := by
  simp only [maskedColumn, List.length_append, length_add, List.length_map, neg,
    List.length_ofFn, extent]
  decide

theorem maskedColumn_at (m : Map B K) (trace : Columns B) (r : Pads B) (j : Fin 301)
    (extent : (trace j).length = 65536) (x : K) :
    evaluate (maskedColumn m trace r j) x = row m trace r x j := by
  simp only [maskedColumn, Algebra.evalAppend, eval_add, evalNeg, length_add, lengthNeg,
    List.length_map, List.length_ofFn, extent, row, traceView, padEval]
  change _ + x^65536 * _ = _
  grind only

def tracePolynomial (m : Map B K) (u : Inputs B K) (r : Pads B) (j : Fin 301) : List K :=
  maskedColumn m u.trace r j

theorem traceExtent (m : Map B K) (u : Inputs B K) (r : Pads B) (j : Fin 301) :
    (tracePolynomial m u r j).length = 65698 :=
  maskedColumn_length m u.trace r j (u.extent j)

theorem trace_at (m : Map B K) (u : Inputs B K) (r : Pads B) (j : Fin 301) (x : K) :
    evaluate (tracePolynomial m u r j) x = row m u.trace r x j :=
  maskedColumn_at m u.trace r j (u.extent j) x

/-- Apply the common 78-coefficient pad to both coefficient halves. -/
def quotientPolynomials (u : Inputs B K) (r : Pads B) (t : QuotientPad K) : List K × List K :=
  let (lo, hi) := u.split r
  let pad := List.ofFn t
  ((lo ++ List.replicate (65536-lo.length) 0) ++ pad, add hi (neg pad))

def quotientAt (u : Inputs B K) (r : Pads B) (x : K) : K × K :=
  (evaluate (u.split r).1 x, evaluate (u.split r).2 x)

omit [Field B] in
private theorem prefixExtent (u : Inputs B K) (r : Pads B) :
    ((u.split r).1 ++ List.replicate (65536-(u.split r).1.length) (0:K)).length = 65536 := by
  have h := u.low r
  simp only [List.length_append, List.length_replicate]
  omega

omit [Field B] in
theorem quotientExtents (u : Inputs B K) (r : Pads B) (t : QuotientPad K) :
    (quotientPolynomials u r t).1.length = 65614 ∧ (quotientPolynomials u r t).2.length ≤ 65731 := by
  constructor
  · rw [quotientPolynomials, List.length_append, prefixExtent, List.length_ofFn]
  · simp only [quotientPolynomials, length_add, neg, List.length_map, List.length_ofFn]
    exact Nat.max_le.mpr ⟨u.high r, by decide⟩

omit [Field B] in
theorem chunks_at (u : Inputs B K) (r : Pads B) (t : QuotientPad K) (x : K) :
    (evaluate (quotientPolynomials u r t).1 x, evaluate (quotientPolynomials u r t).2 x) =
      chunks (quotientAt u r) t x := by
  simp only [quotientPolynomials, Algebra.evalAppend, prefixExtent, zeroPad, Semiring.mul_zero,
    Semiring.add_zero, eval_add, evalNeg, chunks, quotientAt, padEval, identityMap, List.map_id]
  simp only [AddCommGroup.sub_eq_add_neg]


private def coefficients [DecidableEq K] (m : Map B K) (u : Inputs B K)
    (z zNext lambda : K) (r : Pads B) (t : QuotientPad K) : Option (List K) :=
  CompositionPolynomial.compose z zNext lambda (List.replicate 131072 0)
    (List.ofFn (tracePolynomial m u r)) (quotientPolynomials u r t).1 (quotientPolynomials u r t).2

private theorem available [DecidableEq K] (m : Map B K) (u : Inputs B K) (z zNext lambda : K)
    (distinct : zNext ≠ z) (r : Pads B) (t : QuotientPad K) :
    ∃ p, coefficients m u z zNext lambda r t = some p ∧ p.length = 131072 := by
  obtain ⟨lo, hi⟩ := quotientExtents u r t
  obtain ⟨p, ok, size, _⟩ := CompositionPolynomial.q77_zero_complete z zNext lambda
    (tracePolynomial m u r) (quotientPolynomials u r t).1 (quotientPolynomials u r t).2 distinct
    (fun j => by rw [traceExtent]; decide) (by rw [lo]; decide) (Nat.le_trans hi (by decide))
  exact ⟨p, ok, size⟩

/-- Read the coefficients of a successful producer run into the fixed FRI array.
Distinct OOD points certify the extent for every choice of trace and quotient pad. -/
noncomputable def source [DecidableEq K] (m : Map B K) (u : Inputs B K)
    (z zNext lambda : K) (distinct : zNext ≠ z) : Source B K where
  witness := u.trace
  quotient := quotientAt u
  deep := fun r t =>
    let h := available m u z zNext lambda distinct r t
    let p := Classical.choose h
    fun i => p[i.val]'(by rw [(Classical.choose_spec h).2]; exact i.isLt)

private theorem zero_coefficients [DecidableEq K] (m : Map B K) (u : Inputs B K)
    (z zNext lambda : K) (distinct : zNext ≠ z) (r : Pads B) (t : QuotientPad K) :
    coefficients m u z zNext lambda r t =
      some (List.ofFn ((source m u z zNext lambda distinct).deep r t)) := by
  let h := available m u z zNext lambda distinct r t
  let p := Classical.choose h
  have ok := (Classical.choose_spec h).1
  have size : p.length = 131072 := (Classical.choose_spec h).2
  refine ok.trans (congrArg some ?_)
  change p = List.ofFn _
  apply List.ext_getElem
  · exact size.trans List.length_ofFn.symm
  · intro i hi hj
    rw [List.getElem_ofFn]
    rfl

/-- The complete FRI coefficient array is the successful output of the modeled
producer on the original columns, raw quotient split, and all three sampled pads. -/
theorem masked_coefficients [DecidableEq K] (m : Map B K) (u : Inputs B K)
    (z zNext lambda : K) (distinct : zNext ≠ z) (c : Coins B K) :
    let src := source m u z zNext lambda distinct
    CompositionPolynomial.compose z zNext lambda (List.ofFn c.composition)
      (List.ofFn (tracePolynomial m u c.trace)) (quotientPolynomials u c.trace c.quotient).1
      (quotientPolynomials u c.trace c.quotient).2 =
      some (List.ofFn (fun i => c.composition i + src.deep c.trace c.quotient i)) :=
  CompositionPolynomial.compose_add_mask _ _ _ _ _ _ _ _ (zero_coefficients m u z zNext lambda distinct _ _)

theorem prepared [DecidableEq K] (m : Map B K) (u : Inputs B K)
    (rot z lambda : K) (distinct : rot*z ≠ z) :
    Nonempty (CompositionView.Prepared m (source m u z (rot*z) lambda distinct) rot z lambda) :=
  ⟨⟨tracePolynomial m u, quotientPolynomials u, fun r j => Nat.le_of_eq (traceExtent m u r j),
    fun r t => Nat.le_of_eq (quotientExtents u r t).1, fun r t => (quotientExtents u r t).2,
    trace_at m u, chunks_at u, zero_coefficients m u z (rot*z) lambda distinct⟩⟩

/-- For two families of private trace coefficients and their quotient splits, the
actual q77 coefficient builder gives the same fixed algebraic disclosure after a
bijection of all mask coins. Only the shared AIR identity of the unmasked quotient
remains as a witness-side hypothesis. -/
theorem honest_view [IsCharP B modulus] [DecidableEq K] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z) (a b : Inputs B K) (air : Air K) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let valid := fun (u : Inputs B K) => ∀ r x, x ∈ z :: nodes →
      (x^65536-1) * ((quotientAt u r x).1 + x^65536*(quotientAt u r x).2) =
        air x (row m u.trace r x) (row m u.trace r (rot*x))
    let src := fun u => source m u z (rot*z) lambda (CompositionView.nonsingular m z ood).1
    valid a → valid b → ∃ s : Translation B K, ∀ c : Coins B K,
      s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c ∧
      ∀ {Fri : Type w} (fri : CompositionPad K → Fri),
        (src b).answers m (s.forward c) nodes z (rot*z) fri =
          (src a).answers m c nodes z (rot*z) fri := by
  intro rot nodes valid src ha hb
  have distinct := (CompositionView.nonsingular m z ood).1
  obtain ⟨pa⟩ := prepared m a rot z lambda distinct
  obtain ⟨pb⟩ := prepared m b rot z lambda distinct
  exact CompositionView.q77_fixed_view m σ frobenius fixed period decoded z lambda ood
    (src a) (src b) air pa pb ha hb

end Fastpq.MaskedCoefficients
