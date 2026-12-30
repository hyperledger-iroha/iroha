import Fastpq.Security.Quantum
import Fastpq.Security.HybridExample

/-! Appendix C.3. The empty cell and all possible response labels span one
reflection block. The rare side is the side of the database flag *opposite*
the empty coordinate. This is needed both when an insertion creates the flag
and when it removes one. We use squared amplitudes, so the argument applies
to the reflection about the difference of the empty and uniform vectors
without requiring a square-root primitive in the scalar ring. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.CompressedCell
open Std Lean.Grind Hybrid Quantum Oracle
attribute [local instance] Semiring.natCast

def basis (o : Alphabet) (a : Address) : List (Option Nat) :=
  none :: (o.values a).map some

noncomputable def flag (test : Test) (d : Table) (a : Address) : Option Nat → Bool := by
  classical
  exact fun x => decide (flagged test (match x with
    | none => d
    | some y => (a,y)::d))

theorem opposite (test : Test) (d : Table) (a : Address) (y : Nat) :
    (flag test d a (some y) == !flag test d a none) = changes test d a y := by
  classical
  by_cases h : flagged test d <;> by_cases k : flagged test ((a,y)::d) <;>
    simp [flag,changes,h,k]

variable {R : Type} [CommRing R]

/-- Each nonempty label has half the uniform answer weight. -/
structure Axis (o : Alphabet) (a : Address) (v : Option Nat → R) : Prop where
  empty : 2 * (v none)^2 = 1
  answer : ∀ y ∈ o.values a, 2 * ((o.values a).length : R) * (v (some y))^2 = 1

private theorem rows (xs : List Nat) (s : R) (v : Option Nat → R)
    (weight : ∀ y ∈ xs, 2*s*(v (some y))^2 = 1) :
    2*s * mass (xs.map some) v = (xs.length : R) := by
  induction xs with
  | nil => simp only [mass, total, List.map_nil, List.length_nil, Semiring.natCast_zero]; grind
  | cons y ys ih =>
    have h := weight y (.head _)
    have ht := ih (fun z hz => weight z (.tail _ hz))
    rw [List.length_cons, Semiring.natCast_succ]
    change 2*s*((v (some y))^2 + mass (ys.map some) v) = _
    grind

private theorem selected (xs : List Nat) (s : R) (v : Option Nat → R)
    (test : Test) (d : Table) (a : Address)
    (weight : ∀ y ∈ xs, 2*s*(v (some y))^2 = 1) :
    2*s * mass (xs.map some) (part (flag test d a) (!flag test d a none) v) =
      (xs.countP (changes test d a) : R) := by
  induction xs with
  | nil => simp only [mass, total, List.map_nil, List.countP_nil, Semiring.natCast_zero]; grind
  | cons y ys ih =>
    have h := weight y (.head _)
    have ht := ih (fun z hz => weight z (.tail _ hz))
    rw [List.countP_cons, Semiring.natCast_add]
    let w := part (flag test d a) (!flag test d a none) v
    change 2*s*((w (some y))^2 + mass (ys.map some) w) = _
    have head : w (some y) = if changes test d a y then v (some y) else 0 := by
      simp only [w,part,restrictTo,opposite]
    rw [head]
    cases he : changes test d a y <;>
      simp only [if_true, Bool.false_eq_true, if_false, Semiring.natCast_zero,
        Semiring.natCast_one] <;> unfold w <;> grind

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem size_pos (o : Alphabet) (a : Address) : (0:R) < (o.values a).length := by
  have h := OrderedRing.natCast_le_natCast_of_le 1 _ (Nat.le_trans
    (show 1 ≤ 2^256 by decide) (o.size a)) (R := R)
  rw [Semiring.natCast_one] at h
  exact Std.lt_of_lt_of_le OrderedRing.zero_lt_one h

theorem unit {o : Alphabet} {a : Address} {v : Option Nat → R} (hv : Axis o a v) :
    mass (basis o a) v = 1 := by
  let s : R := ((o.values a).length : R)
  have h := rows (o.values a) s v hv.answer
  have e : 2*s*mass (basis o a) v = 2*s := by
    change 2*s*((v none)^2 + mass ((o.values a).map some) v) = 2*s
    have half := congrArg (fun x => s*x) hv.empty
    have eq : ((o.values a).length : R) = s := rfl
    grind
  have p : 0 < 2*s := by
    have ps : 0 < s := size_pos _ _
    grind
  by_cases hl : mass (basis o a) v < 1
  · have := OrderedRing.mul_lt_mul_of_pos_left hl p
    grind
  by_cases hr : 1 < mass (basis o a) v
  · have := OrderedRing.mul_lt_mul_of_pos_left hr p
    grind
  grind

theorem rare {o : Alphabet} {test : Test} {ε : Rat} (e : HybridExample.Embedding R)
    (rate : localRate o test ε) (a : Address) (d : Table) {t : Nat} (small : d.length < t)
    {v : Option Nat → R} (hv : Axis o a v) :
    2 * mass (basis o a) (part (flag test d a) (!flag test d a none) v) ≤
      e.f (delta ε t) := by
  have h := e.le (insertion rate a d small)
  rw [e.mul, e.natural, e.natural] at h
  let s : R := ((o.values a).length : R)
  let w := part (flag test d a) (!flag test d a none) v
  have zero : w none = 0 := by
    unfold w part restrictTo
    cases hx : flag test d a none <;> simp [hx]
  have cnt := selected (o.values a) s v test d a hv.answer
  have eq : s*(2*mass (basis o a) w) = ((o.values a).countP (changes test d a) : R) := by
    change s*(2*((w none)^2 + mass ((o.values a).map some) w)) = _
    rw [zero, ← cnt]
    unfold w
    grind
  change 2 * mass (basis o a) w ≤ _
  by_cases bad : e.f (delta ε t) < 2 * mass (basis o a) w
  · have hl := OrderedRing.mul_lt_mul_of_pos_left bad (show 0 < s from size_pos o a)
    rw [eq] at hl
    exact False.elim (Std.not_lt_of_ge h hl)
  grind

/-- Data to identify a coordinate block. The phase and input amplitudes
may depend on every other cell and workspace register. -/
def Identified (o : Alphabet) (test : Test) (t : Nat) (b : Block R (Option Nat)) : Prop :=
  ∃ (a : Address) (d : Table), d.length < t ∧ b.xs = basis o a ∧ b.flag = flag test d a ∧ Axis o a b.axis

/-- Build the direct-sum layer consumed by Quantum.growth. No small-side
mass or unit-norm hypothesis on the axes is required from the caller. -/
def layer {o : Alphabet} {test : Test} {ε : Rat} {t : Nat}
    (e : HybridExample.Embedding R) (rate : localRate o test ε)
    (blocks : List (Block R (Option Nat)))
    (norm : total blocks (fun b => mass b.xs b.input) = 1)
    (id : ∀ b ∈ blocks, Identified o test t b) :
    Layer R (Option Nat) (e.f (delta ε t)) where
  blocks := blocks
  norm := norm
  unit := by
    intro b hb
    obtain ⟨a,d,_,hx,_,hv⟩ := id b hb
    rw [hx]
    exact unit hv
  rare := by
    intro b hb
    obtain ⟨a,d,small,hx,hf,hv⟩ := id b hb
    rw [hx,hf]
    exact ⟨_, rare e rate a d small hv⟩

end Fastpq.Security.CompressedCell
