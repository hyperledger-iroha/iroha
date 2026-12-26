import Reference

/-!
Localize a mask correction to two columns differing only in their low
bit. All equality weights retain their full seven-variable indices.
-/
namespace RankTwo.Phases
open Lean.Grind Setup RankTwo.Coupled RankTwo.Rows RankTwo.AdaptiveLine
open scoped Classical

inductive Phase where
  | wires
  | products
  | quotient
  deriving DecidableEq

def owner (j : Bits 7) : Phase :=
  let i := number 7 j
  if 47 ≤ i ∧ i < 100 then .wires
  else if 100 ≤ i ∧ i < 110 then .products
  else .quotient

def digits : (n : Nat) → Nat → Bits n
  | 0, _ => PUnit.unit
  | n+1, i => (decide (i % 2 = 1), digits n (i/2))

def pivot : Phase → Bits 6
  | .wires => digits 6 24
  | .products => digits 6 50
  | .quotient => digits 6 55

theorem occupied (p : Phase) (d : Bool) : owner (d, pivot p) = p := by
  cases p <;> cases d <;> decide +kernel

variable {K : Type u} [Field K]

def part (p : Phase) (A : Matrix K) : Matrix K :=
  fun j => if owner j = p then A j else fun _ => 0

def ready (tail : Vec K 6) : Prop :=
  ∀ p, chi 6 tail (pivot p) ≠ 0

private theorem singleton (n : Nat) (a : K) (k j : Bits n) :
    Reference.slot n k a j = (if j = k then a else 0) := by
  induction n with
  | zero => cases k; cases j; simp [Reference.slot]
  | succ n ih =>
    obtain ⟨x,k⟩ := k
    obtain ⟨y,j⟩ := j
    cases x <;> cases y <;> simp only [Reference.slot,ih] <;> grind

private theorem indicator (n : Nat) (a : K) (k : Bits n) (t : Vec K n) :
    mle n (fun j => if j = k then a else 0) t = chi n t k * a := by
  rw [← Reference.evaluate]
  unfold mle dot
  congr 1
  funext j
  rw [singleton]; grind

private theorem scaled_zero (x u : K) (q : Table K 15)
    (h : atX 15 x q = 0) : atX 15 x (fun j => u*q j) = 0 := by
  have e : atX 15 x (fun j => u*q j) = u*atX 15 x q := by
    unfold atX dot
    rw [← total_scale]
    congr 1
    funext j
    grind
  rw [e,h]; grind

/-- The correction is base-valued and vanishes at both endpoints in
    every column. Its global projection realizes any prescribed
    conjugate-zero row polynomial using just one full pair. -/
theorem localize (s : Conj K) (p : Phase) (r z b : K) (tail : Vec K 6)
    (nz : r - s.app r ≠ 0) (h : ready tail) (q : Table K 15)
    (qz : atX 15 z q = 0) (qz' : atX 15 (s.app z) q = 0)
    (qb : atX 15 b q = 0) (qb' : atX 15 (s.app b) q = 0) :
    ∃ T : Matrix K, base s T ∧ part p T = T ∧
      cols 7 15 T z = (fun _ => 0) ∧ cols 7 15 T b = (fun _ => 0) ∧
      ∀ x, mle 7 (fun j => T j x) (r,tail) = q x := by
  let a := chi 6 tail (pivot p)
  have nz' : a ≠ 0 := h p
  have unit : a*a⁻¹ = 1 := by grind
  let Q := fun j => a⁻¹*q j
  obtain ⟨U,ub,uz,uv,uh⟩ := putBack s 0 15 r z b PUnit.unit nz Q
    (scaled_zero z _ q qz) (scaled_zero _ _ q qz')
    (scaled_zero b _ q qb) (scaled_zero _ _ q qb')
  let T : Matrix K := fun j => if j.2 = pivot p then U (j.1,PUnit.unit) else fun _ => 0
  have vanish (x : K) (v : cols 1 15 U x = (fun _ => 0)) :
      cols 7 15 T x = (fun _ => 0) := by
    funext j
    change atX 15 x (T j) = 0
    by_cases e : j.2 = pivot p
    · unfold T; rw [if_pos e]; exact congrFun v (j.1,PUnit.unit)
    · unfold T; rw [if_neg e,Reference.at_zero]
  refine ⟨T,?_,?_,vanish z uz,vanish b uv,?_⟩
  · intro j x
    unfold T; split
    · exact ub (j.1,PUnit.unit) x
    · exact s.zero
  · funext ⟨d,j⟩
    by_cases e : j = pivot p
    · subst j; rw [part,if_pos (occupied p d)]
    · simp [part,T,e]
  · intro x
    have foldT :
        fold 6 r (fun j => T j x) = (fun j => if j = pivot p then
            fold 0 r (fun j => U j x) PUnit.unit else 0) := by
      funext j
      by_cases e : j = pivot p
      · subst j; simp [T,fold]
      · simp only [T,fold,if_neg e]; grind
    have hU : fold 0 r (fun j => U j x) PUnit.unit = Q x := by
      have e := uh x
      rw [← fold_mle] at e
      change fold 0 r (fun j => U j x) PUnit.unit * (1 : K) = Q x at e
      grind
    rw [← fold_mle,foldT,indicator,hU]
    change a * (a⁻¹*q x) = q x
    grind

#print axioms occupied
#print axioms localize
end RankTwo.Phases
