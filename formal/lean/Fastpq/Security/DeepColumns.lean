import Fastpq.Security.InteractiveWidth

/-! Arbitrary q77 answers, including ones with no polynomial preimage.
The field formulas at a base point recover all the columns required by the
interactive agreement argument. We use the same shared inverse as the point
evaluator, and prove equality to its optimized expression in source order. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::const TRACE_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::const COMPONENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn interpolate(self, first:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.DeepColumns
open Lean.Grind GraphDegree FixedView CompositionEvaluation
open OpeningPrivacy FixedAirInputs FixedColumnGeometry
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B K : Type} [Field B] [Field K]

/-- A projected trace column has an affine interpolant through its two
answers. The division is used only away from those two points. -/
def trace (z zNext : K) (f : K → K) (a b : K) : DeepColumn K :=
  ⟨true,z,zNext,fun x => line z zNext x a b,f,
    fun x => (f x - line z zNext x a b) * ((x-z)*(x-zNext))⁻¹⟩

/-- A quotient chunk has a single OOD value. Its inverse of X-z is
obtained by multiplying the shared inverse by X-zNext. -/
def chunk (z zNext : K) (f : K → K) (a : K) : DeepColumn K :=
  ⟨false,z,zNext,fun _ => a,f,fun x => (f x-a) * ((x-zNext)*((x-z)*(x-zNext))⁻¹)⟩

def columns (w : Joined K) (z zNext : K) (opened : OodAnswers K) (i : Fin 303) : DeepColumn K :=
  if lt : i.val < 301 then
    trace z zNext (fun x => w x (some i)) (opened.current ⟨i.val,lt⟩) (opened.next ⟨i.val,lt⟩)
  else chunk z zNext (fun x => w x (some i))
    (if i.val = 301 then opened.quotient.1 else opened.quotient.2)

theorem retained (w : Joined K) (z zNext : K) (o : OodAnswers K) (i : Fin 301) :
    columns w z zNext o (slot i) =
      trace z zNext (fun x => project w x i) (o.current i) (o.next i) := by
  simp only [columns,slot,dif_pos i.isLt]
  rfl

theorem chunks (w : Joined K) (z zNext : K) (o : OodAnswers K) :
    columns w z zNext o 301 = chunk z zNext (low w) o.quotient.1 ∧
    columns w z zNext o 302 = chunk z zNext (high w) o.quotient.2 := by
  exact ⟨rfl,rfl⟩

private theorem affine (z zNext a b : K) : Represented 2 (fun x => line z zNext x a b) := by
  let slope := (b-a)*(zNext-z)⁻¹
  refine ⟨[a-slope*z,slope],Nat.le_refl _,?_⟩
  intro x
  simp only [evaluate,Semiring.mul_zero,Semiring.add_zero,line,slope]
  grind only

theorem valid (w : Joined K) (z zNext : K) (o : OodAnswers K) {D : List K}
    (outside : ∀ x ∈ D, x ≠ z ∧ x ≠ zNext) (i : Fin 303) :
    ColumnData D (columns w z zNext o i) := by
  unfold columns
  split
  · refine ⟨affine _ _ _ _,?_⟩
    intro x hx
    have e := (query_denominators z zNext x (outside x hx).1 (outside x hx).2).1
    simp only [factor,trace,↓reduceIte]
    grind only
  · refine ⟨PolynomialBounds.mono (PolynomialBounds.constant _) (by decide),?_⟩
    intro x hx
    have e := (query_denominators z zNext x (outside x hx).1 (outside x hx).2).2
    simp only [factor,chunk,Bool.false_eq_true,↓reduceIte]
    grind only

/-- The verifier starts with the opening of the independent mask, then uses
powers one through 606 for the trace and quotient pairs. -/
def value (w : Joined K) (z zNext : K) (o : OodAnswers K) (lambda x : K) :=
  maskWord w x + CompositionView.batched z zNext lambda x (project w x) (low w x,high w x) o

theorem terms (w : Joined K) (z zNext : K) (o : OodAnswers K) :
    (deepPairs (List.ofFn (columns w z zNext o))).length = 606 := by
  rw [deepPairs_length,List.length_ofFn]

private def series (r : K) (f : Fin 301 → K) (is : List (Fin 301)) :=
  (is.map f).foldr (fun v t => v + r*t) 0

private theorem series_all (r : K) (f : Fin 301 → K) :
    series (r*r) f (List.ofFn id) = weighted r f := by
  rw [series,List.map_ofFn]
  rfl

private theorem cons (f : K → K) (fs : List (K → K)) (r x : K) :
    batch (f::fs) r x = f x + r * batch fs r x := rfl

/-- Induct over the projected columns with an arbitrary suffix. Each
pair advances the weight of that suffix by exactly two powers. -/
private theorem traces (w : Joined K) (z zNext : K) (o : OodAnswers K) (r x : K)
    (is : List (Fin 301)) (tail : List (DeepColumn K)) :
    batch (deepPairs (is.map (fun i => columns w z zNext o (slot i)) ++ tail)) r x =
    (series (r*r) (project w x) is -
      line z zNext x (series (r*r) o.current is) (series (r*r) o.next is)) *
      (1+r*(x*x)) * ((x-z)*(x-zNext))⁻¹ + (r*r)^is.length * batch (deepPairs tail) r x := by
  induction is with
  | nil =>
    simp only [List.map_nil,List.nil_append,List.length_nil,series,List.foldr_nil,
      Semiring.pow_zero,line]
    grind only
  | cons i is ih =>
    rw [List.map_cons,List.cons_append,deepPairs,cons,cons,ih,retained]
    simp only [trace,shifted,↓reduceIte,series,List.map_cons,List.foldr_cons,
      List.length_cons,Semiring.pow_succ,line]
    grind only

private theorem quotient (w : Joined K) (z zNext : K) (o : OodAnswers K) (r x : K) :
    batch (deepPairs [columns w z zNext o 301,columns w z zNext o 302]) r x =
      ((low w x + (r*r)*high w x) - (o.quotient.1 + (r*r)*o.quotient.2)) *
      (1+r*x)*(x-zNext)*((x-z)*(x-zNext))⁻¹ := by
  rw [(chunks w z zNext o).1,(chunks w z zNext o).2]
  simp only [deepPairs,cons,chunk,shifted,Bool.false_eq_true,↓reduceIte,
    show batch ([] : List (K → K)) r x = 0 from rfl]
  grind only

private theorem order (w : Joined K) (z zNext : K) (o : OodAnswers K) :
    List.ofFn (columns w z zNext o) =
    (List.ofFn id).map (fun i => columns w z zNext o (slot i)) ++
      [columns w z zNext o 301, columns w z zNext o 302] := by
  rw [List.ofFn_add (n := 301) (m := 2),List.map_ofFn]
  rfl

/-- Exact optimized value at every x. This identity even covers lambda
zero. The separate column data theorem uses nonsingularity on the domain. -/
theorem batch_value (w : Joined K) (z zNext : K) (o : OodAnswers K) (r : K) :
    batch (maskWord w :: deepPairs (List.ofFn (columns w z zNext o))) r =
      value w z zNext o r := by
  funext x
  rw [cons,order,traces,quotient,series_all,series_all,series_all,List.length_ofFn,
    evenPowers,value,CompositionView.batched,optimized_formula]
  change _ + _ * (_ + r^602 * _) = _
  grind only

/-- Specialize at one decoded leaf. The 301 base words are processed by
the native four-limb dot-product model, then the verifier multiplies by the
challenge and adds the mask opening. Only the opened row must match here. -/
theorem native_value [IsCharP K QuerySampler.modulus] (g : K) (root : g^4 = 7)
    (w : Joined K) (z zNext : K) (o : OodAnswers K)
    (lambda : FieldExtension.Coefficients (BitVec 64)) (x : K) (row : Fin 301 → BitVec 64)
    (same : project w x = fun i => ((row i).toNat : K)) :
    let r := FieldExtension.evaluate (lambda.map BitVec.toNat) g
    batch (maskWord w :: deepPairs (List.ofFn (columns w z zNext o))) r x =
      (((FieldExtension.evaluate (nativeBatchRow lambda row) g -
          line z zNext x (weighted r o.current) (weighted r o.next)) * (1+r*(x*x)) +
        ((low w x+(r*r)*high w x) - (o.quotient.1+(r*r)*o.quotient.2)) *
          (r^602*(1+r*x))*(x-zNext)) * ((x-z)*(x-zNext))⁻¹) * r + maskWord w x := by
  intro r
  rw [batch_value,value,CompositionView.batched,same,optimized_eq_reference]
  have eq := native_evaluation_eq_reference g root z zNext x lambda row o.current o.next
    (low w x,high w x) o.quotient
  rw [← eq,AddCommMonoid.add_comm,CommSemiring.mul_comm r]

variable [IsCharP B QuerySampler.modulus] [DecidableEq K]

/-- The actual scalar OOD comparison implies every field of Claims. No
honest trace, coefficient bound or algebraic consistency of openings on
the evaluation domain is assumed. -/
theorem claims (m : Map B K) (d : PublicData K) (alpha : Fin 923 → K)
    (w : Joined K) {D : List K} (base : ∀ x ∈ D, ∃ b, m.apply b = x)
    {z : K} (outside : ¬ ∃ b, m.apply b = z) (o : OodAnswers K)
    (ok : HonestVerifier.oodAccepts
      (AirNumerator.compiledAir d.ledger d.statement alpha (d.checker m)) z o = true) :
    Claims D w (CandidateWidth.numerator m d alpha) z
      (columns w z (m.apply (rotation : B)*z) o) := by
  let zn := m.apply (rotation : B)*z
  obtain ⟨neq,clear⟩ := CompositionView.nonsingular m z outside
  apply CandidateWidth.checked_claims
  · apply valid
    intro x hx
    obtain ⟨b,rfl⟩ := base x hx
    exact clear b
  · intro i x
    unfold columns
    split <;> rfl
  · intro i
    unfold columns
    split <;> rfl
  · intro i
    rw [retained]
    rfl
  · intro i
    rw [retained]
    rfl
  · have cur (i : Fin 301) : (columns w z zn o (slot i)).line z = o.current i := by
      rw [retained]
      exact (line_endpoints _ _ _ _ neq).1
    have nxt (i : Fin 301) : (columns w z zn o (slot i)).line zn = o.next i := by
      rw [retained]
      exact (line_endpoints _ _ _ _ neq).2
    rw [funext cur,funext nxt,(chunks w z zn o).1,(chunks w z zn o).2]
    exact ok

end Fastpq.Security.DeepColumns
