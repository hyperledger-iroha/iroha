import Fastpq.PolynomialBounds

/-! The q77 list estimate and polynomial uniqueness for Appendix C.2.
Counts below are integers, including the exact threshold comparison
`6 * hits ≥ domain.length`. Candidate equality is equality of polynomial
functions, so adding trailing zero coefficients creates no extra candidate. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security
open Lean.Grind Fastpq.GraphDegree
open Sumeragi.Availability.Interpolation (evaluate recoversAny)
noncomputable section
open scoped Classical
variable {A : Type u} {B : Type v} {K : Type w}

/-- A finite sum over a list, retaining multiplicities of paths after a fold. -/
def tally (xs : List A) (f : A → Nat) := (xs.map f).sum

@[simp] theorem tally_nil (f : A → Nat) : tally [] f = 0 := rfl

@[simp] theorem tally_cons (a : A) (xs : List A) (f : A → Nat) :
    tally (a::xs) f = f a + tally xs f := by simp [tally]

theorem tally_const (xs : List A) (c : Nat) :
    tally xs (fun _ => c) = xs.length * c := by
  induction xs <;> simp [*, Nat.succ_mul, Nat.add_comm]

theorem tally_mono {xs : List A} {f g : A → Nat}
    (h : ∀ x ∈ xs, f x ≤ g x) : tally xs f ≤ tally xs g := by
  induction xs with
  | nil => exact Nat.le_refl _
  | cons x xs ih =>
    rw [tally_cons, tally_cons]
    exact Nat.add_le_add (h x (.head _)) (ih fun y hy => h y (.tail _ hy))

theorem tally_congr {xs : List A} {f g : A → Nat}
    (h : ∀ x ∈ xs, f x = g x) : tally xs f = tally xs g :=
  Nat.le_antisymm (tally_mono fun x hx => Nat.le_of_eq (h x hx))
    (tally_mono fun x hx => Nat.le_of_eq (h x hx).symm)

theorem tally_add (xs : List A) (f g : A → Nat) :
    tally xs (fun x => f x + g x) = tally xs f + tally xs g := by
  induction xs <;> simp only [tally_nil, tally_cons, *] <;> omega

theorem tally_scale (xs : List A) (f : A → Nat) (c : Nat) :
    tally xs (fun x => c * f x) = c * tally xs f := by
  induction xs <;> simp [*, Nat.mul_add]

theorem tally_swap (xs : List A) (ys : List B) (f : A → B → Nat) :
    tally xs (fun x => tally ys (f x)) = tally ys (fun y => tally xs (fun x => f x y)) := by
  induction xs <;> simp only [tally_nil, tally_cons, tally_add, tally_const, Nat.mul_zero, *]

def flag (p : Prop) : Nat := if p then 1 else 0

theorem flag_mono {p q : Prop} (h : p → q) : flag p ≤ flag q := by
  by_cases hp : p
  · simp [flag, hp, h hp]
  · simp [flag, hp]

def agreeing (xs : List A) (p : A → Prop) := xs.filter (fun x => decide (p x))

theorem agreeing_count (xs : List A) (p : A → Prop) :
    (agreeing xs p).length = tally xs (fun x => flag (p x)) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    unfold agreeing at *
    by_cases h : p x <;> simp [flag, h, ih, Nat.add_comm]

theorem on_agreeing {xs : List A} {p : A → Prop} {x : A} :
    x ∈ agreeing xs p ↔ x ∈ xs ∧ p x := by simp [agreeing]

/-- Interpolation supplies both the root bound and uniqueness for shifted words. -/
theorem polynomial_unique [Field K] {f g : K → K} {n : Nat} (hf : Represented n f)
    (hg : Represented n g) (xs : List K) (nd : xs.Nodup) (size : n ≤ xs.length)
    (same : ∀ x ∈ xs, f x = g x) : f = g := by
  obtain ⟨p, hp, ep⟩ := hf
  obtain ⟨q, hq, eq⟩ := hg
  funext x
  have a := recoversAny xs nd p (Nat.le_trans hp size) f (fun y _ => (ep y).symm) x
  have b := recoversAny xs nd q (Nat.le_trans hq size) f
    (fun y hy => (same y hy).trans (eq y).symm) x
  exact (a.trans (ep x)).symm.trans (b.trans (eq x))

theorem polynomial_roots [Field K] {f : K → K} {n : Nat} (hf : Represented n f)
    {y : K} (nonzero : f y ≠ 0) (xs : List K) (nd : xs.Nodup) :
    tally xs (fun x => flag (f x = 0)) < n := by
  rw [← agreeing_count]
  apply Nat.lt_of_not_ge
  intro many
  have h := polynomial_unique hf (PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _))
    _ (nd.sublist List.filter_sublist) many (fun _ hx => (on_agreeing.mp hx).2)
  exact nonzero (congrFun h y)

private theorem binary_square (p : Prop) : flag p * flag p = flag p := by
  by_cases h : p <;> simp [flag,h]

/-- The cross term counts intersections with all earlier candidates. -/
private theorem cross (xs : List A) (cs : List B) (hit : B → A → Prop)
    (b : B) (cap : Nat)
    (overlap : ∀ c ∈ cs, tally xs (fun x => flag (hit b x) * flag (hit c x)) ≤ cap) :
    tally xs (fun x => flag (hit b x) * tally cs (fun c => flag (hit c x))) ≤
      cs.length * cap := by
  simp only [← tally_scale]
  rw [tally_swap, ← tally_const]
  exact tally_mono overlap

/-- Count ordered pairs, retaining the diagonal as the first moment.
We write k(k-1) as k²-k and move the subtraction to the left. -/
private theorem second_moment (xs : List A) (cs : List B) (hit : B → A → Prop)
    (cap : Nat) (nd : cs.Nodup)
    (overlap : ∀ b ∈ cs, ∀ c ∈ cs, b ≠ c →
      tally xs (fun x => flag (hit b x) * flag (hit c x)) ≤ cap) :
    let j := fun x => tally cs (fun c => flag (hit c x))
    tally xs (fun x => j x * j x) + cs.length * cap ≤
      tally xs j + cs.length * cs.length * cap := by
  induction cs with
  | nil => simp [tally_const]
  | cons b cs ih =>
    obtain ⟨fresh, unique⟩ := List.nodup_cons.mp nd
    have old := ih unique (fun a ha c hc => overlap a (.tail _ ha) c (.tail _ hc))
    let j := fun x => tally cs (fun c => flag (hit c x))
    let v := fun x => flag (hit b x)
    have cr : tally xs (fun x => v x * j x) ≤ cs.length * cap :=
      cross xs cs hit b cap (fun c hc =>
        overlap b (.head _) c (.tail _ hc) (by intro h; exact fresh (h ▸ hc)))
    have expansion : (fun x => (v x+j x)*(v x+j x)) =
        fun x => v x + (2 * (v x * j x) + j x*j x) := by
      funext x
      have hv : v x * v x = v x := binary_square _
      rw [Nat.add_mul, Nat.mul_add, Nat.mul_add, hv, Nat.mul_comm (j x) (v x)]
      omega
    change tally xs (fun x => (v x+j x)*(v x+j x)) + (cs.length+1)*cap ≤
      tally xs (fun x => v x+j x) + (cs.length+1)*(cs.length+1)*cap
    rw [expansion, tally_add, tally_add, tally_scale, tally_add]
    simp only [Nat.add_mul, Nat.mul_add, Nat.one_mul, Nat.mul_one]
    change tally xs (fun x => j x * j x) + cs.length * cap ≤
      tally xs j + cs.length * cs.length * cap at old
    omega

/-- The integer inequality (j-2)(j-3) ≥ 0 strengthens the variance estimate. -/
private theorem occupancy (j : Nat) : 5*j ≤ j*j + 6 := by
  by_cases h : 3 ≤ j
  · have e : j*j + 6 = 5*j + (j-2)*(j-3) := by
      have a : j = j-3+3 := by omega
      have b : j-2 = j-3+1 := by omega
      have c : j*j = (j-3+3)*(j-3+3) := congrArg (fun z => z*z) a
      rw [b,c]
      simp only [Nat.add_mul, Nat.mul_add, Nat.one_mul]
      omega
    omega
  · have : j = 0 ∨ j = 1 ∨ j = 2 := by omega
    rcases this with rfl|rfl|rfl <;> decide

theorem twelve_candidates (xs : List A) (cs : List B) (hit : B → A → Prop)
    (size : xs.length = 8388608) (nd : cs.Nodup)
    (close : ∀ c ∈ cs, xs.length ≤ 6 * tally xs (fun x => flag (hit c x)))
    (overlap : ∀ b ∈ cs, ∀ c ∈ cs, b ≠ c →
      tally xs (fun x => flag (hit b x) * flag (hit c x)) ≤ 131071) :
    cs.length ≤ 12 := by
  apply Nat.le_of_not_gt
  intro many
  let ys := cs.take 13
  have len : ys.length = 13 := by unfold ys; rw [List.length_take]; omega
  have sub : ys ⊆ cs := List.take_subset _ _
  let j := fun x => tally ys (fun c => flag (hit c x))
  have one : ys.length * xs.length ≤ 6 * tally xs j := by
    unfold j
    rw [← tally_const, tally_swap, ← tally_scale]
    exact tally_mono fun c hc => close c (sub hc)
  have two := second_moment xs ys hit 131071 (nd.sublist (List.take_sublist _ _))
    (fun b hb c hc => overlap b (sub hb) c (sub hc))
  change tally xs (fun x => j x*j x) + ys.length * 131071 ≤
    tally xs j + ys.length * ys.length * 131071 at two
  have low : tally xs (fun x => 5*j x) ≤ tally xs (fun x => j x*j x + 6) :=
    tally_mono fun x _ => occupancy (j x)
  rw [tally_scale, tally_add, tally_const] at low
  rw [len,size] at one
  rw [len] at two
  rw [size] at low
  omega

/-- A candidate may contain all 301 row coordinates, both chunks and the mask.
The same argument applies to the earlier row commitment alone. -/
theorem q77_candidates [Field K] (xs : List K) (word : K → A → K)
    (cs : List (K → A → K)) (size : xs.length = 8388608)
    (distinct : xs.Nodup) (nd : cs.Nodup)
    (bounded : ∀ c ∈ cs, ∀ a, Represented 131072 (fun x => c x a))
    (close : ∀ c ∈ cs, xs.length ≤ 6*tally xs (fun x => flag (c x = word x))) :
    cs.length ≤ 12 := by
  apply twelve_candidates xs cs (fun c x => c x = word x) size nd close
  intro b hb c hc ne
  let pred := fun x => b x = word x ∧ c x = word x
  have bound : (agreeing xs pred).length < 131072 := by
    apply Nat.lt_of_not_ge
    intro many
    apply ne
    funext x a
    have eq := polynomial_unique (bounded b hb a) (bounded c hc a) (agreeing xs pred)
      (distinct.sublist List.filter_sublist) many (fun y hy =>
        congrFun ((on_agreeing.mp hy).2.1.trans (on_agreeing.mp hy).2.2.symm) a)
    exact congrFun eq x
  have le : tally xs (fun x => flag (b x = word x)*flag (c x = word x)) ≤
      tally xs (fun x => flag (pred x)) := by
    apply tally_mono
    intro x _
    by_cases h : b x = word x <;> by_cases k : c x = word x <;> simp [pred, flag, h, k]
  rw [← agreeing_count] at le
  omega

end
end Fastpq.Security
