import Fastpq.Security.PrivacyFiber
import Fastpq.Security.QuotientPad

/-! Appendix C.4. Condition on the two OOD rows, current rows, both
quotient openings and the entire composition polynomial. Every compatible
trace pad has exactly one lift to the three independent mask arrays. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Retention
open Lean.Grind OpeningPrivacy OpeningView FixedView QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K]

/-- Only the restrictions of these functions to the disclosed positions matter. -/
structure View (K : Type) where
  known : K → PrivateRow K
  pieces : K → K × K
  polynomial : CompositionPad K

def View.total (v : View K) (x : K) := (v.pieces x).1 + x^65536 * (v.pieces x).2

def Shows (m : Map B K) (s : Source B K) (nodes : List K) (rot z : K)
    (v : View K) (c : Coins B K) : Prop :=
  row m s.witness c.trace (rot*z) = v.known (rot*z) ∧
  (∀ x ∈ z :: nodes, row m s.witness c.trace x = v.known x ∧
    chunks (s.quotient c.trace) c.quotient x = v.pieces x) ∧
  (fun i => c.composition i + s.deep c.trace c.quotient i) = v.polynomial

def population (m : Map B K) (s : Source B K) (nodes : List K) (rot z : K)
    (v : View K) (all : List (Coins B K)) :=
  (all.filter (fun c => decide (Shows m s nodes rot z v c))).map Coins.trace

private theorem split (m : Map B K) (s : Source B K) (nodes : List K) (rot z : K)
    (v : View K) {air : Air K} {rel : Relation K}
    (honest : s.Honest m nodes rot z air rel)
    (off : ∀ x ∈ z :: nodes, x^65536-1 ≠ 0) (c : Coins B K) :
    Shows m s nodes rot z v c ↔
      retained m s.witness air nodes rot z v.known v.total c.trace ∧
      (∀ x ∈ z :: nodes, padEval identityMap c.quotient x =
        (s.quotient c.trace x).2 - (v.pieces x).2) ∧
      (fun i => c.composition i + s.deep c.trace c.quotient i) = v.polynomial := by
  constructor
  · rintro ⟨next,opened,f⟩
    refine ⟨⟨next,?_⟩,?_,f⟩
    · intro x hx
      obtain ⟨current,piece⟩ := opened x hx
      refine ⟨current,?_⟩
      rw [← current, ← honest.quotient _ x hx, View.total, ← piece]
      simp only [chunks]
      grind only
    · intro x hx
      rw [← (opened x hx).2]
      simp only [chunks]
      grind only
  · rintro ⟨⟨next,known⟩,high,f⟩
    refine ⟨next,?_,f⟩
    intro x hx
    obtain ⟨current,h⟩ := known x hx
    have a := honest.quotient c.trace x hx
    rw [current,h] at a
    have same := congrArg (fun y => (x^65536-1)⁻¹ * y) a
    simp only [← Semiring.mul_assoc, Field.inv_mul_cancel (off x hx), Semiring.one_mul,
      View.total] at same
    refine ⟨current,Prod.ext ?_ ?_⟩ <;> simp only [chunks,high x hx] <;> grind only

variable [IsCharP B modulus]

/-- The high part fixes the 78-coefficient mask by interpolation. Given
that mask, subtraction from the retained polynomial fixes the last mask.
The resulting projection has multiplicity one, even when queries overlap
their successors or the OOD point has degree two. -/
theorem uniform (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (s : Source B K) (v : View K)
    (all : List (Coins B K)) (unique : all.Nodup) (full : ∀ c, c ∈ all)
    {air : Air K} {rel : Relation K} :
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let rs := population m s nodes rot z v all
    s.Honest m nodes rot z air rel →
    rs.Nodup ∧ (∀ r, r ∈ rs ↔ retained m s.witness air nodes rot z v.known v.total r) := by
  intro nodes rot rs honest
  have off (x : K) (hx : x ∈ z :: nodes) : x^65536-1 ≠ 0 :=
    offTraceOnCoset m σ frobenius fixed indices z ood x
      (currentAndNext m σ indices ((Geometry.initialRoot : B)^128) z x hx).1
  have iff := split m s nodes rot z v honest off
  have pad (r : Pads B) := q77PadUnique m decoded z ood
    (fun x => (s.quotient r x).2 - (v.pieces x).2)
  have inj (a b : Coins B K) (ha : Shows m s nodes rot z v a)
      (hb : Shows m s nodes rot z v b) (same : a.trace = b.trace) : a = b := by
    obtain ⟨_,a₁,a₂⟩ := (iff a).mp ha
    obtain ⟨_,b₁,b₂⟩ := (iff b).mp hb
    obtain ⟨t,_,uniq⟩ := pad a.trace
    rw [← same] at b₁ b₂
    have eq := (uniq _ a₁).trans (uniq _ b₁).symm
    rw [← eq] at b₂
    have sums := a₂.trans b₂.symm
    have eq' : a.composition = b.composition := by
      funext j
      have e := congrFun sums j
      grind only
    cases a; cases b
    simp only [Coins.mk.injEq]
    exact ⟨same,eq,eq'⟩
  constructor
  · let xs := all.filter (fun c => decide (Shows m s nodes rot z v c))
    have sub (i : Nat) (hi : i < xs.length) : Shows m s nodes rot z v xs[i] :=
      of_decide_eq_true (List.mem_filter.mp (List.getElem_mem hi : xs[i] ∈ xs)).2
    change (xs.map Coins.trace).Nodup
    rw [List.Nodup,List.pairwise_map]
    apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt eq
    have nd : xs.Nodup := List.Pairwise.filter _ unique
    exact List.pairwise_iff_getElem.mp nd i j hi hj lt (inj _ _ (sub i hi) (sub j hj) eq)
  · intro r
    constructor
    · intro h
      obtain ⟨c,mem,rfl⟩ := List.mem_map.mp h
      exact ((iff c).mp (of_decide_eq_true (List.mem_filter.mp mem).2)).1
    · intro h
      obtain ⟨t,hit,_⟩ := pad r
      let c : Coins B K := ⟨r,t,fun i => v.polynomial i - s.deep r t i⟩
      refine List.mem_map.mpr ⟨c,List.mem_filter.mpr ⟨full c,decide_eq_true
        ((iff c).mpr ⟨h,hit,?_⟩)⟩,rfl⟩
      funext i
      dsimp only [c]
      grind only

end
end Fastpq.Security.Retention
