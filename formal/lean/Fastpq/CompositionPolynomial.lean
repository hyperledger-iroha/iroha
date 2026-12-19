import Sumeragi.AvailabilityInterpolation
import Fastpq.CompositionEvaluation

/-! The coefficient operations in the masked DEEP producer, over the canonical
field interpretation. Coefficients are low degree first. Each successful synthetic
division drops the high zero left by the in-place loop. Zero-filled scratch beyond
the active extent is implicit. Resource admission and canonical decoding precede
this model. -/
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::const DEGREE_BOUND:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn prepare(self, points:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn divide_linear_exact(
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn interpolate(self, first:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:

namespace Fastpq.CompositionPolynomial
open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate)
variable {F : Type u} [Field F]

/-- Coefficient-wise addition extends the shorter input with zeroes. -/
def add : List F → List F → List F
  | [], q => q
  | p, [] => p
  | a::p, b::q => (a+b) :: add p q

theorem length_add (p q : List F) : (add p q).length = max p.length q.length := by
  match p, q with
  | [], _ => simp [add]
  | _::_, [] => simp [add]
  | a::p,b::q => simp [add, length_add p q, Nat.succ_max_succ]

theorem eval_add (p q : List F) (x : F) :
    evaluate (add p q) x = evaluate p x + evaluate q x := by
  match p, q with
  | [], _ => simp [add, evaluate, AddCommMonoid.zero_add]
  | _::_, [] => simp [add, evaluate, Semiring.add_zero]
  | a::p,b::q =>
    simp only [add, evaluate, eval_add p q x]
    grind

def scale (a : F) (p : List F) := p.map (a*·)

theorem eval_scale (a x : F) (p : List F) :
    evaluate (scale a p) x = a*evaluate p x := by
  induction p with
  | nil => simp [scale, evaluate, Semiring.mul_zero]
  | cons b p ih =>
    change a*b+x*evaluate (scale a p) x = a*(b+x*evaluate p x)
    rw [ih]
    grind

/-- The descending loop carries the value at the division point and writes the
previous carry into each quotient coefficient. The highest written carry is zero. -/
def synthetic (a : F) : List F → F × List F
  | [] => (0, [])
  | [b] => (b, [])
  | b::c::cs =>
    let (v,q) := synthetic a (c::cs)
    (b+a*v, v::q)

private theorem division (a x : F) (p : List F) :
    (synthetic a p).1 = evaluate p a ∧
    evaluate p x = evaluate p a + (x-a)*evaluate (synthetic a p).2 x ∧
    (synthetic a p).2.length = p.length-1 := by
  match p with
  | [] => simp [synthetic, evaluate, Semiring.mul_zero, Semiring.add_zero]
  | [b] => simp [synthetic, evaluate, Semiring.mul_zero, Semiring.add_zero]
  | b::c::cs =>
    obtain ⟨carry, divided, size⟩ := division a x (c::cs)
    simp only [synthetic, evaluate, List.length_cons] at *
    constructor
    · rw [carry]
    constructor
    · rw [carry]; grind
    · omega

/-- Reject a nonzero complete remainder. -/
def divideExact [DecidableEq F] (a : F) (p : List F) : Option (List F) :=
  if (synthetic a p).1 = 0 then some (synthetic a p).2 else none

theorem exact_iff [DecidableEq F] (a : F) (p q : List F) :
    divideExact a p = some q ↔ evaluate p a = 0 ∧ (synthetic a p).2 = q := by
  simp [divideExact, (division a a p).1]

/-- Weighted scratch accumulation across private columns. The next coefficient
weight is returned for the first quotient chunk. -/
def mix (step weight : F) : List (List F) → List F × F
  | [] => ([], weight)
  | p::ps =>
    let (rest, next) := mix step (weight*step) ps
    (add (scale weight p) rest, next)

private theorem mix_width (step weight : F) (ps : List (List F)) (n : Nat)
    (h : ∀ p ∈ ps, p.length ≤ n) : (mix step weight ps).1.length ≤ n := by
  induction ps generalizing weight with
  | nil => simp [mix]
  | cons p ps ih =>
    simp only [mix, length_add, scale, List.length_map]
    exact Nat.max_le.mpr ⟨h p (.head _), ih _ (fun q hq => h q (.tail _ hq))⟩

private def slope (a b v w : F) := (w-v)*(b-a)⁻¹
private def line (a b v w x : F) := v - slope a b v w * a + x * slope a b v w

/-- Subtract the affine interpolant of both prepared OOD trace answers. -/
def traceNumerator (a b : F) (p : List F) : List F :=
  let v := evaluate p a
  let w := evaluate p b
  add p [-(v - slope a b v w * a), -(slope a b v w)]

private theorem eval_traceNumerator (a b x : F) (p : List F) :
    evaluate (traceNumerator a b p) x = evaluate p x - line a b (evaluate p a) (evaluate p b) x := by
  simp only [traceNumerator, eval_add, evaluate, line]
  grind

private def quotientNumerator (a : F) (q : List F) := add q [-(evaluate q a)]

private theorem eval_quotientNumerator (a x : F) (q : List F) :
    evaluate (quotientNumerator a q) x = evaluate q x-evaluate q a := by
  simp only [quotientNumerator, eval_add, evaluate]
  grind

/-- The two coefficient shifts and the independent mask. -/
def assemble (mask tr qr : List F) (lam : F) : List F :=
  add mask (add (add tr (0 :: 0 :: scale lam tr)) (add qr (0 :: scale lam qr)))

private theorem assemble_at (mask tr qr : List F) (lam x : F) :
    evaluate (assemble mask tr qr lam) x = evaluate mask x +
      (1+lam*x*x)*evaluate tr x + (1+lam*x)*evaluate qr x := by
  simp only [assemble, eval_add, evaluate, eval_scale]
  grind

/-- The exact divisions the producer calls once the trace and the two quotient
chunks have been weighted. Honest prepared OOD values come from the same source. -/
def composeMixed [DecidableEq F] (a b lam : F) (mask trace halves : List F) :
    Option (List F) := do
  let once ← divideExact a (traceNumerator a b trace)
  let twice ← divideExact b once
  let q ← divideExact a (quotientNumerator a halves)
  return assemble mask twice q lam

/-- Start the private column weights at λ, multiply by λ² at each column,
then continue the same sequence over the two quotient chunks. -/
def compose [DecidableEq F] (a b lam : F) (mask : List F) (cols : List (List F))
    (q₀ q₁ : List F) : Option (List F) :=
  let tr := mix (lam*lam) lam cols
  let q := (mix (lam*lam) tr.2 [q₀,q₁]).1
  composeMixed a b lam mask tr.1 q

private theorem honestDivisions [DecidableEq F] (a b : F) (distinct : b ≠ a)
    (tr halves : List F) :
    ∃ once twice q,
      divideExact a (traceNumerator a b tr) = some once ∧
      divideExact b once = some twice ∧
      divideExact a (quotientNumerator a halves) = some q := by
  let p := traceNumerator a b tr
  have diff : b-a ≠ 0 := by grind only
  have inv := Field.mul_inv_cancel diff
  have atA : evaluate p a = 0 := by simp only [p, eval_traceNumerator, line]; grind only
  have atB : evaluate p b = 0 := by simp only [p, eval_traceNumerator, line, slope]; grind only
  let once := (synthetic a p).2
  have id₁ := (division a b p).2.1
  rw [atB, atA, AddCommMonoid.zero_add] at id₁
  have atB' : evaluate once b = 0 := (Field.of_mul_eq_zero id₁.symm).resolve_left diff
  have halfZero : evaluate (quotientNumerator a halves) a = 0 := by
    rw [eval_quotientNumerator]; grind only
  exact ⟨once, _, _, (exact_iff ..).2 ⟨atA,rfl⟩,
    (exact_iff ..).2 ⟨atB',rfl⟩, (exact_iff ..).2 ⟨halfZero,rfl⟩⟩

private theorem divResult [DecidableEq F] {a : F} {p q : List F}
    (ok : divideExact a p = some q) (x : F) :
    evaluate p x = (x-a)*evaluate q x ∧ q.length = p.length-1 := by
  obtain ⟨zero, rfl⟩ := (exact_iff ..).1 ok
  obtain ⟨_, eq, size⟩ := division a x p
  exact ⟨by rw [eq, zero, AddCommMonoid.zero_add], size⟩

/-- The producer's two high-zero checks follow from the two trace divisions and
the one chunk division. Shifting them back by two and one fits the original
131072-coefficient mask for the full accepted range of source extents. -/
theorem mixed_complete [DecidableEq F] (a b lam : F) (mask tr halves : List F)
    (distinct : b ≠ a) (minSize : 2 ≤ mask.length)
    (trSize : tr.length ≤ mask.length) (qSize : halves.length ≤ mask.length) :
    ∃ p, composeMixed a b lam mask tr halves = some p ∧ p.length = mask.length ∧
      ∀ x, x ≠ a → x ≠ b →
      evaluate p x = evaluate mask x +
        ((evaluate tr x - line a b (evaluate tr a) (evaluate tr b) x)*(1+lam*(x*x)) +
         (evaluate halves x-evaluate halves a)*(1+lam*x)*(x-b)) *
          ((x-a)*(x-b))⁻¹ := by
  obtain ⟨once, twice, q, d₁, d₂, d₃⟩ := honestDivisions a b distinct tr halves
  refine ⟨assemble mask twice q lam, by simp [composeMixed, d₁, d₂, d₃], ?_, ?_⟩
  · have l₁ := (divResult d₁ a).2
    have l₂ := (divResult d₂ a).2
    have l₃ := (divResult d₃ a).2
    simp only [traceNumerator, quotientNumerator, length_add, List.length_cons, List.length_nil]
      at l₁ l₃
    simp only [assemble, length_add, List.length_cons, scale, List.length_map]
    omega
  · intro x xa xb
    have e₁ := (divResult d₁ x).1
    have e₂ := (divResult d₂ x).1
    have e₃ := (divResult d₃ x).1
    rw [eval_traceNumerator, e₂] at e₁
    rw [eval_quotientNumerator] at e₃
    have na : x-a ≠ 0 := by grind only
    have nb : x-b ≠ 0 := by grind only
    have cancel := Field.mul_inv_cancel (fun h => (Field.of_mul_eq_zero h).elim na nb)
    change (x-a)*(x-b)*((x-a)*(x-b))⁻¹ = 1 at cancel
    rw [assemble_at, e₁, e₃]
    grind only

private theorem mix_eval (step weight x : F) (ps : List (List F)) :
    evaluate (mix step weight ps).1 x = weight *
      ((ps.map (fun p => evaluate p x)).foldr (fun v rest => v+step*rest) 0) ∧
    (mix step weight ps).2 = weight * step^ps.length := by
  induction ps generalizing weight with
  | nil => simp [mix, evaluate, Semiring.mul_zero, Semiring.pow_zero, Semiring.mul_one]
  | cons p ps ih =>
    obtain ⟨eq, next⟩ := ih (weight*step)
    simp only [mix, eval_add, eval_scale, List.map_cons, List.foldr_cons, List.length_cons,
      Semiring.pow_succ, eq, next]
    constructor <;> grind only

private theorem trace_value (a x : F) (cols : Fin 301 → List F) :
    evaluate (mix (a*a) a (List.ofFn cols)).1 x =
      a * CompositionEvaluation.weighted a (fun j => evaluate (cols j) x) := by
  have eq := (mix_eval (a*a) a x (List.ofFn cols)).1
  simpa only [List.map_ofFn, Function.comp_def, CompositionEvaluation.weighted] using eq

private theorem quotient_value (lam x : F) (cols : Fin 301 → List F) (q₀ q₁ : List F) :
    evaluate (mix (lam*lam) (mix (lam*lam) lam (List.ofFn cols)).2 [q₀,q₁]).1 x =
      lam*lam^602 * (evaluate q₀ x + (lam*lam)*evaluate q₁ x) := by
  rw [(mix_eval ..).1, (mix_eval (lam*lam) lam x (List.ofFn cols)).2]
  simp only [List.map_cons, List.map_nil, List.foldr_cons, List.foldr_nil, Semiring.mul_zero,
    Semiring.add_zero, List.length_ofFn, CompositionEvaluation.evenPowers]

private theorem line_hom (a b x lam y v : F) :
    line a b (lam*y) (lam*v) x = lam*CompositionEvaluation.line a b x y v := by
  simp only [line, slope, CompositionEvaluation.line]
  grind only

/-- For all 301 admitted private columns and both quotient chunks, composition
succeeds and keeps the entire 2N-cell output. At every nonsingular query it
evaluates to the explicit mask plus λ times the optimized verifier query.
The interpolation answers are computed by evaluating the original polynomials
at a and b before λ is consumed. -/
theorem q77_complete [DecidableEq F] (a b lam : F) (cols : Fin 301 → List F) (q₀ q₁ mask : List F)
    (distinct : b ≠ a) (trSize : ∀ i, (cols i).length ≤ 131072)
    (loSize : q₀.length ≤ 131072) (hiSize : q₁.length ≤ 131072) (maskSize : mask.length = 131072) :
    ∃ p, compose a b lam mask (List.ofFn cols) q₀ q₁ = some p ∧ p.length = 131072 ∧
      ∀ x, x ≠ a → x ≠ b → evaluate p x = evaluate mask x +
        lam * CompositionEvaluation.optimizedValue a b x lam (fun j => evaluate (cols j) x)
          (fun j => evaluate (cols j) a) (fun j => evaluate (cols j) b)
          (evaluate q₀ x, evaluate q₁ x) (evaluate q₀ a, evaluate q₁ a) := by
  let batch := mix (lam*lam) lam (List.ofFn cols)
  let halves := (mix (lam*lam) batch.2 [q₀,q₁]).1
  have trBound : batch.1.length ≤ mask.length := by
    rw [maskSize]
    apply mix_width
    intro p hp
    obtain ⟨j, rfl⟩ := List.mem_ofFn.mp hp
    exact trSize j
  have qBound : halves.length ≤ mask.length := by
    rw [maskSize]
    apply mix_width
    intro p hp
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hp
    rcases hp with rfl | rfl
    · exact loSize
    · exact hiSize
  obtain ⟨p, ok, size, eval⟩ := mixed_complete a b lam mask batch.1 halves distinct
    (by rw [maskSize]; decide) trBound qBound
  refine ⟨p, ok, size.trans maskSize, fun x xa xb => ?_⟩
  rw [eval x xa xb, CompositionEvaluation.optimized_formula]
  simp only [batch, halves, trace_value, quotient_value, line_hom]
  generalize (lam^602) = w
  grind only

private theorem zeroMask (n : Nat) (x : F) : evaluate (List.replicate n 0) x = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => simp [List.replicate_succ, evaluate, ih, Semiring.mul_zero, Semiring.add_zero]

/-- The unmasked additive DEEP term as an actual bounded coefficient vector.
Any challenge is allowed, including zero. -/
theorem q77_zero_complete [DecidableEq F] (a b lam : F) (cols : Fin 301 → List F) (q₀ q₁ : List F)
    (distinct : b ≠ a) (trSize : ∀ i, (cols i).length ≤ 131072)
    (loSize : q₀.length ≤ 131072) (hiSize : q₁.length ≤ 131072) :
    ∃ p, compose a b lam (List.replicate 131072 0) (List.ofFn cols) q₀ q₁ = some p ∧
      p.length = 131072 ∧ ∀ x, x ≠ a → x ≠ b →
        evaluate p x = lam * CompositionEvaluation.optimizedValue a b x lam
          (fun j => evaluate (cols j) x) (fun j => evaluate (cols j) a)
          (fun j => evaluate (cols j) b) (evaluate q₀ x, evaluate q₁ x)
          (evaluate q₀ a, evaluate q₁ a) := by
  obtain ⟨p, ok, len, eval⟩ := q77_complete a b lam cols q₀ q₁ (List.replicate 131072 0)
    distinct trSize loSize hiSize List.length_replicate
  exact ⟨p, ok, len, fun x xa xb => by
    simpa only [zeroMask, AddCommMonoid.zero_add] using eval x xa xb⟩

private theorem add_pad {n : Nat} (r d : Fin n → F) (xs : List F)
    (seed : add (List.replicate n 0) xs = List.ofFn d) :
    add (List.ofFn r) xs = List.ofFn (fun i => r i + d i) := by
  induction n generalizing xs with
  | zero => simpa [add] using seed
  | succ n ih =>
    rw [List.replicate_succ, List.ofFn_succ] at seed
    rw [List.ofFn_succ, List.ofFn_succ (f := fun i => r i + d i)]
    cases xs with
    | nil =>
      simp only [add, List.cons.injEq] at seed ⊢
      constructor
      · rw [← seed.1, Semiring.add_zero]
      · have h : add (List.replicate n 0) ([] : List F) = List.ofFn (fun i => d i.succ) := by
          cases hz : List.replicate n (0:F) <;> simpa [hz,add] using seed.2
        have t := ih (fun i => r i.succ) (fun i => d i.succ) [] h
        cases hr : List.ofFn (fun i : Fin n => r i.succ) <;> simpa [hr,add] using t
    | cons x xs =>
      simp only [add, List.cons.injEq, AddCommMonoid.zero_add] at seed ⊢
      exact ⟨by rw [seed.1], ih _ _ xs seed.2⟩

private theorem assemble_add_mask {n : Nat} (r d : Fin n → F) (tr qr : List F) (lam : F)
    (seed : assemble (List.replicate n 0) tr qr lam = List.ofFn d) :
    assemble (List.ofFn r) tr qr lam = List.ofFn (fun i => r i + d i) :=
  add_pad r d _ seed

private theorem mixed_add_mask [DecidableEq F] {n : Nat} (a b lam : F) (tr q : List F)
    (r d : Fin n → F) (seed : composeMixed a b lam (List.replicate n 0) tr q = some (List.ofFn d)) :
    composeMixed a b lam (List.ofFn r) tr q = some (List.ofFn (fun i => r i + d i)) := by
  cases e₁ : divideExact a (traceNumerator a b tr) with
  | none => simp [composeMixed, e₁] at seed
  | some once =>
    cases e₂ : divideExact b once with
    | none => simp [composeMixed, e₁, e₂] at seed
    | some twice =>
      cases e₃ : divideExact a (quotientNumerator a q) with
      | none => simp [composeMixed, e₁, e₃] at seed
      | some qr =>
        simp [composeMixed, e₁, e₂, e₃] at seed ⊢
        exact assemble_add_mask r d twice qr lam seed

/-- The producer adds the independent mask coefficient by coefficient. This
identity also determines the polynomial at either OOD point and before any
commitment, query or fold. -/
theorem compose_add_mask [DecidableEq F] (a b lam : F) (cols : Fin 301 → List F)
    (q₀ q₁ : List F) (r d : Fin 131072 → F)
    (seed : compose a b lam (List.replicate 131072 0) (List.ofFn cols) q₀ q₁ =
      some (List.ofFn d)) :
    compose a b lam (List.ofFn r) (List.ofFn cols) q₀ q₁ =
      some (List.ofFn (fun i => r i + d i)) :=
  mixed_add_mask a b lam _ _ r d seed

end Fastpq.CompositionPolynomial
