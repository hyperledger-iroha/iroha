import Fastpq.Security.Oracle

/-! Appendix C.3. Real-coordinate query blocks. Each query applies two
reflections around a diagonal sign. We bound leakage from each reflection
and sum over all address, character and workspace branches before bounding
the growth of the flagged norm. The scalar ring may include irrational
amplitudes. Complex coordinates can be split into real pairs. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.Quantum
open Std Lean.Grind Hybrid
attribute [local instance] Semiring.natCast
variable {R A B : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

def dot (xs : List A) (v w : A → R) := total xs fun i => v i * w i

theorem positive (xs : List A) (v : A → R) : 0 ≤ mass xs v :=
  total_nonneg _ fun _ => OrderedRing.sq_nonneg

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem shifted (xs : List A) (v w : A → R) (a b : R) :
    mass xs (fun i => a*v i + b*w i) =
    a^2*mass xs v + 2*a*b*dot xs v w + b^2*mass xs w := by
  simp only [mass, dot, ← total_mul, ← total_add]
  congr 1; funext; grind

theorem cauchy (xs : List A) (v w : A → R) :
    (dot xs v w)^2 ≤ mass xs v * mass xs w := by
  have z (ys : List A) (h : mass ys v = 0) : dot ys v w = 0 := by
    induction ys with
    | nil => rfl
    | cons i ys ih =>
      change (v i)^2 + mass ys v = 0 at h
      have := positive ys v
      have := OrderedRing.sq_nonneg (a := v i)
      have a : mass ys v = 0 := by grind
      have b := square_bound (x := v i) (b := 0) (le_refl _) (by grind)
      change v i * w i + dot ys v w = 0
      specialize ih a
      have h0 : v i = 0 := by grind
      rw [h0, ih]; grind
  by_cases he : mass xs v = 0
  · rw [z xs he, he]; grind
  have m := positive xs v
  have h := positive xs (fun i => (-(dot xs v w))*v i + mass xs v * w i)
  rw [shifted] at h
  by_cases ok : (dot xs v w)^2 ≤ mass xs v * mass xs w
  · exact ok
  have := OrderedRing.mul_pos (show 0 < mass xs v by grind)
    (show 0 < (dot xs v w)^2 - mass xs v * mass xs w by grind)
  grind

def reflect (xs : List A) (v w : A → R) (i : A) := w i - 2*dot xs v w*v i

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem isometry {xs : List A} {v : A → R} (unit : mass xs v = 1) (w : A → R) :
    mass xs (reflect xs v w) = mass xs w := by
  have eq : reflect xs v w = fun i => (-(2*dot xs v w))*v i + 1*w i := by
    funext; unfold reflect; grind
  rw [eq, shifted, unit]; grind

abbrev part (f : A → Bool) (b : Bool) (w : A → R) : A → R :=
  restrictTo (fun i => f i == b) w

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem partition (xs : List A) (f : A → Bool) (w : A → R) :
    mass xs (part f true w) + mass xs (part f false w) = mass xs w := by
  simp only [mass, ← total_add]
  congr 1; funext i; cases e : f i <;> simp [part, restrictTo, e] <;> grind

theorem decrease (xs : List A) (f : A → Bool) (w : A → R) (b : Bool) :
    mass xs (part f b w) ≤ mass xs w := by
  have := partition xs f w
  have := positive xs (part f true w)
  have := positive xs (part f false w)
  cases b <;> grind

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem cross (xs : List A) (f : A → Bool) (v w : A → R) :
    mass xs (part f true (reflect xs v (part f false w))) =
      4 * (dot xs (part f false v) w)^2 * mass xs (part f true v) := by
  have e : dot xs v (part f false w) = dot xs (part f false v) w := by
    unfold dot; congr 1; funext i; cases h : f i <;> simp [part,restrictTo,h] <;> grind
  simp only [mass, ← total_mul]
  congr 1; funext i
  simp only [part, restrictTo, reflect] at e ⊢
  rw [e]
  by_cases h : f i = true <;> simp [h] <;> grind

/-- One cross block of a reflection leaks at most 2δ of the input
mass. The statement handles a flag change in *either* direction. -/
theorem leak {xs : List A} {f : A → Bool} {v w : A → R} {δ : R}
    (unit : mass xs v = 1) (b : Bool) (small : 2*mass xs (part f b v) ≤ δ) :
    mass xs (part f true (reflect xs v (part f false w))) ≤ 2*δ*mass xs w := by
  rw [cross]
  have h := cauchy xs (part f false v) w
  have h1 := OrderedRing.mul_le_mul_of_nonneg_right h (positive xs (part f true v))
  have both : 4 * mass xs (part f false v) * mass xs (part f true v) ≤ 2*δ := by
    have l := decrease xs f v true
    have r := decrease xs f v false
    have ht := OrderedRing.mul_le_mul_of_nonneg_right l (positive xs (part f false v))
    have hf := OrderedRing.mul_le_mul_of_nonneg_right r (positive xs (part f true v))
    rw [unit] at ht hf
    cases b <;> grind
  have := OrderedRing.mul_le_mul_of_nonneg_right both (positive xs w)
  grind

/-- Minkowski for the direct sum of a family of blocks, in squared form.
The two components in each block need not be orthogonal. -/
theorem combine (bs : List B) (xs : B → List A) (u v : B → A → R)
    {a b : R} (ha : 0 ≤ a) (hb : 0 ≤ b)
    (left : total bs (fun j => mass (xs j) (u j)) ≤ a^2)
    (right : total bs (fun j => mass (xs j) (v j)) ≤ b^2) :
    total bs (fun j => mass (xs j) (fun i => u j i + v j i)) ≤ (a+b)^2 := by
  let outer := bs.flatMap fun j => (xs j).map (fun i => (j,i))
  have flat (u : B → A → R) :
      mass outer (fun x => u x.1 x.2) = total bs (fun j => mass (xs j) (u j)) := by
    have append (l r : List (B × A)) (w : B × A → R) :
        mass (l ++ r) w = mass l w + mass r w := by
      induction l with
      | nil => simp only [mass, List.nil_append, total]; grind
      | cons x l ih =>
        simp only [mass, List.cons_append, total] at ih ⊢
        grind
    have block (j : B) (l : List A) :
        mass (l.map (fun i => (j,i))) (fun x => u x.1 x.2) = mass l (u j) := by
      induction l with
      | nil => rfl
      | cons i l ih =>
        simp only [List.map_cons, mass, total] at ih ⊢
        rw [ih]
    unfold outer
    clear outer left right
    induction bs with
    | nil => rfl
    | cons j js ih => rw [List.flatMap_cons, append, block, ih, total]
  let x := fun z : B × A => u z.1 z.2
  let y := fun z : B × A => v z.1 z.2
  rw [← flat] at left right ⊢
  have h₁ := OrderedRing.mul_le_mul_of_nonneg_right left (positive outer y)
  have h₂ := OrderedRing.mul_le_mul_of_nonneg_left right (OrderedRing.sq_nonneg (a := a))
  have h := cauchy outer x y
  have cs := square_bound (x := dot outer x y) (b := a*b)
    (OrderedRing.mul_nonneg ha hb) (by
      unfold x y at *
      grind)
  have eq := shifted outer x y 1 1
  simp only [Semiring.one_mul] at eq
  change mass outer (fun z => x z + y z) ≤ _
  change mass outer x ≤ _ at left
  change mass outer y ≤ _ at right
  grind


/-- A block fixes the query address, response character, other database
cells and work-register indices. Its input need not have unit mass. -/
structure Block (R A : Type) where
  xs : List A
  flag : A → Bool
  axis : A → R
  input : A → R

def Block.initial (b : Block R A) := mass b.xs (part b.flag true b.input)
def Block.final (b : Block R A) :=
  mass b.xs (part b.flag true (reflect b.xs b.axis b.input))
def Block.keep (b : Block R A) :=
  part b.flag true (reflect b.xs b.axis (part b.flag true b.input))
def Block.enter (b : Block R A) :=
  part b.flag true (reflect b.xs b.axis (part b.flag false b.input))

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Block.split (b : Block R A) :
    b.final = mass b.xs (fun i => b.keep i + b.enter i) := by
  have e : dot b.xs b.axis b.input =
      dot b.xs b.axis (part b.flag true b.input) +
      dot b.xs b.axis (part b.flag false b.input) := by
    simp only [dot, ← total_add]
    congr 1; funext i; cases h : b.flag i <;> simp [part, restrictTo, h] <;> grind
  unfold final keep enter
  congr 1; funext i
  simp only [part, restrictTo, reflect] at e ⊢
  rw [e]
  by_cases h : b.flag i = true <;> simp [h] <;> grind

structure Layer (R A : Type) [CommRing R] [LE R] (δ : R) where
  blocks : List (Block R A)
  norm : total blocks (fun b => mass b.xs b.input) = 1
  unit : ∀ b ∈ blocks, mass b.xs b.axis = 1
  rare : ∀ b ∈ blocks, ∃ s, 2*mass b.xs (part b.flag s b.axis) ≤ δ

theorem on_support {u v : B → R} (xs : List B) (le : ∀ i ∈ xs, u i ≤ v i) :
    total xs u ≤ total xs v := by
  induction xs with
  | nil => exact le_refl _
  | cons j js ih =>
    have ht := ih fun i hi => le i (.tail _ hi)
    have hj := le j (.head _)
    rw [total,total]; grind

theorem growth {δ a b : R} (l : Layer R A δ)
    (ha : 0 ≤ a) (hb : 0 ≤ b) (cost : 2*δ ≤ b^2)
    (before : total l.blocks Block.initial ≤ a^2) :
    total l.blocks Block.final ≤ (a+b)^2 := by
  have k : total l.blocks (fun x => mass x.xs x.keep) ≤ a^2 := by
    apply le_trans _ before
    apply on_support
    intro j hj
    have h := decrease j.xs j.flag (reflect j.xs j.axis (part j.flag true j.input)) true
    rw [isometry (l.unit j hj)] at h
    exact h
  have m : total l.blocks (fun x => mass x.xs x.enter) ≤ b^2 := by
    have e : total l.blocks (fun x => mass x.xs x.enter) ≤
        total l.blocks (fun x => 2*δ*mass x.xs x.input) := by
      apply on_support
      intro j hj
      obtain ⟨c,h⟩ := l.rare j hj
      exact leak (l.unit j hj) c h
    rw [total_mul, l.norm, Semiring.mul_one] at e
    exact le_trans e cost
  rw [show (Block.final : Block R A → R) =
    fun x => mass x.xs (fun i => x.keep i + x.enter i) from funext Block.split]
  exact combine l.blocks Block.xs Block.keep Block.enter ha hb k m

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
/-- The sign in the response Fourier basis contributes zero growth. -/
theorem diagonal (xs : List A) (f : A → Bool) (w : A → R) (sign : A → Bool) :
    mass xs (part f true (fun i => if sign i then -w i else w i)) =
      mass xs (part f true w) := by
  unfold mass; congr 1; funext i
  cases h : sign i <;> cases e : f i <;> simp [h,e,part,restrictTo] <;> grind

/-- Orthogonal changes on workspace preserve the flagged mass. In this
representation each physical query contributes two reflection layers. -/
inductive History (R A : Type) [CommRing R] [LE R] (δ : R) : Nat → R → Prop where
  | initial : History R A δ 0 0
  | step {n} (l : Layer R A δ) (prev : History R A δ n (total l.blocks Block.initial)) :
      History R A δ (n+1) (total l.blocks Block.final)

theorem progress {δ b q : R} {n : Nat} (run : History R A δ n q)
    (hb : 0 ≤ b) (cost : 2*δ ≤ b^2) :
    q ≤ ((n : R)*b)^2 := by
  induction run with
  | initial => exact OrderedRing.sq_nonneg
  | @step n l _ ih =>
    have h := growth l (OrderedRing.mul_nonneg (show 0 ≤ (n:R) from OrderedRing.natCast_nonneg) hb) hb cost ih
    rw [Semiring.natCast_succ]
    grind

end Fastpq.Security.Quantum
