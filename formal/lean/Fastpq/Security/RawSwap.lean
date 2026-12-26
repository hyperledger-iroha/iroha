import Fastpq.Security.Hybrid

/-! Appendix C.5. A controlled swap of addressed Fourier registers.
The old oracle and the ancillary table have the same frequency alphabet.
Every coordinate carries evidence of a finite joint support. Swapping
the addressed factors is an involution which preserves that support.
The same arbitrary suffix follows either the identity or the swap. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(

namespace Fastpq.Security.RawSwap
open Std Lean.Grind Hybrid
noncomputable section
open scoped Classical
variable {W A V C R I : Type} [CommRing R] {t : Nat} {zero : V}

/-- Support is a property, not an extra basis label. In particular,
different enumerations of the same support describe the same state. -/
structure Register (W A V : Type) (zero : V) (t : Nat) where
  work : W
  live : A → V
  spare : A → V
  sparse : ∃ cells : List A, cells.length ≤ t ∧
    ∀ a, a ∈ cells ↔ live a ≠ zero ∨ spare a ≠ zero

def Register.cells (i : Register W A V zero t) := Classical.choose i.sparse

theorem Register.bound (i : Register W A V zero t) : i.cells.length ≤ t :=
  (Classical.choose_spec i.sparse).1

theorem Register.member (i : Register W A V zero t) (a : A) :
    a ∈ i.cells ↔ i.live a ≠ zero ∨ i.spare a ≠ zero :=
  (Classical.choose_spec i.sparse).2 a

def exchange (targets : A → Bool) (i : Register W A V zero t) : Register W A V zero t where
  work := i.work
  live := mix targets i.live i.spare
  spare := mix targets i.spare i.live
  sparse := by
    refine ⟨i.cells,i.bound,?_⟩
    intro a
    rw [i.member]
    unfold mix
    split
    · exact or_comm
    · rfl

theorem twice (targets : A → Bool) (i : Register W A V zero t) :
    exchange targets (exchange targets i) = i := by
  cases i
  simp only [exchange,mix_swap]

theorem untouched (targets : A → Bool) (i : Register W A V zero t)
    (none : i.cells.any targets ≠ true) : exchange targets i = i := by
  have empty (a : A) (h : targets a = true) : i.live a = zero ∧ i.spare a = zero := by
    have off : a ∉ i.cells := fun mem => none (List.any_eq_true.mpr ⟨a,mem,h⟩)
    rw [i.member] at off
    simp at off
    exact off
  have l : mix targets i.live i.spare = i.live := by
    funext a
    unfold mix
    split
    next h => exact (empty a h).2.trans (empty a h).1.symm
    next => rfl
  have r : mix targets i.spare i.live = i.spare := by
    funext a
    unfold mix
    split
    next h => exact (empty a h).1.trans (empty a h).2.symm
    next => rfl
  cases i
  simp only [exchange] at l r ⊢
  simp only [l,r]

/-- Agreement holds for every vector supported off the targets,
including inputs with nonempty ancillary cells elsewhere. -/
theorem unchanged (targets : A → Bool) (z : Register W A V zero t → R)
    (off : ∀ i, i.cells.any targets = true → z i = 0) :
    z ∘ exchange targets = z := by
  have vanish (i : Register W A V zero t) (moved : exchange targets i ≠ i) : z i = 0 :=
    off i (Classical.byContradiction fun no => moved (untouched targets i no))
  funext i
  rw [Function.comp_apply]
  by_cases fixed : exchange targets i = i
  · rw [fixed]
  · have other : exchange targets (exchange targets i) ≠ exchange targets i := by
      rw [twice]
      exact Ne.symm fixed
    exact (vanish _ other).trans (vanish _ fixed).symm

private theorem perm (xs : List I) (nd : xs.Nodup) (p : I → I)
    (invol : ∀ i, p (p i) = i) (closed : ∀ i ∈ xs, p i ∈ xs) :
    (xs.map p).Perm xs := by
  have once : (xs.map p).Nodup := by
    rw [List.Nodup,List.pairwise_map]
    exact List.Pairwise.imp (fun {a b} ne eq => ne ((invol a).symm.trans
      ((congrArg p eq).trans (invol b)))) nd
  apply List.perm_iff_count.mpr
  intro i
  have same : i ∈ xs.map p ↔ i ∈ xs := by
    constructor
    · intro hi
      obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hi
      exact closed j hj
    · intro hi
      exact List.mem_map.mpr ⟨p i,closed i hi,invol i⟩
  simp only [once.count,nd.count,same]

private theorem reindex (xs : List I) (p : I → I) (h : (xs.map p).Perm xs) (z : I → R) :
    mass xs (z ∘ p) = mass xs z := by
  have mapped (ys : List I) : mass ys (z ∘ p) = mass (ys.map p) z := by
    unfold mass
    induction ys <;> simp only [List.map_nil,List.map_cons,total, *] <;> rfl
  rw [mapped]
  suffices ∀ as bs : List I, as.Perm bs → mass as z = mass bs z from this _ _ h
  intro as bs reorder
  unfold mass
  induction reorder with
  | nil => rfl
  | cons _ _ ih => rw [total,total,ih]
  | swap => simp only [total]; grind only
  | trans _ _ a b => exact a.trans b

/-- The input is fixed before choosing the batch. A fresh ancillary
oracle is a single zero-frequency register in this basis. -/
structure Gate (R C A : Type) [CommRing R] (t : Nat) (hit : C → A → Bool) where
  Work : Type
  Value : Type
  zero : Value
  Out : Type
  xs : List (Register Work A Value zero t)
  unique : xs.Nodup
  closed : ∀ c i, i ∈ xs → exchange (hit c) i ∈ xs
  ys : List Out
  state : Work → (A → Value) → R
  unit : mass xs (fun i => withFresh zero state i.work i.live i.spare) = 1
  suffix : C → Evolution R xs ys
  accept : Out → Bool

variable {hit : C → A → Bool} (g : Gate R C A t hit)

/-- Remove the fresh register to recover the basis before initialization. -/
def before : List (Register W A V zero t) → List (W × (A → V))
  | [] => []
  | i :: xs => if i.spare = (fun _ => zero) then (i.work,i.live) :: before xs else before xs

theorem fresh_mass (xs : List (Register W A V zero t)) (v : W × (A → V) → R) :
    mass xs (fun i => withFresh zero (fun w f => v (w,f)) i.work i.live i.spare) =
      mass (before xs) v := by
  unfold mass
  induction xs with
  | nil => rfl
  | cons i xs ih =>
    rw [total,ih,before]
    by_cases blank : i.spare = (fun _ => zero)
    · rw [if_pos blank,total]
      simp only [withFresh,blank,if_true]
    · rw [if_neg blank]
      simp only [withFresh,blank,if_false]
      grind only

/-- Prepare the old register from a single unit coordinate. Neither
normalization of the input nor an isometry for initialization is required
from the caller. The common prefix cannot inspect the later batch coin. -/
def Gate.ofPrefix (xs : List (Register W A V zero t)) (nd : xs.Nodup)
    (closed : ∀ c i, i ∈ xs → exchange (hit c) i ∈ xs) (ys : List I)
    (prepare : Evolution R [()] (before xs)) (later : C → Evolution R xs ys)
    (accept : I → Bool) : Gate R C A t hit where
  Work := W
  Value := V
  zero := zero
  Out := I
  xs := xs
  unique := nd
  closed := closed
  ys := ys
  state w f := prepare.run (fun _ => 1) (w,f)
  unit := by
    rw [fresh_mass xs (prepare.run (fun _ => 1)),prepare.norm]
    simp only [mass,total]
    grind only
  suffix := later
  accept := accept

theorem Gate.permutation (c : C) : (g.xs.map (exchange (hit c))).Perm g.xs :=
  perm g.xs g.unique _ (twice _) (g.closed c)

def Gate.swapped (c : C) : Evolution R g.xs g.ys where
  run z := (g.suffix c).run (z ∘ exchange (hit c))
  add x y j := (g.suffix c).add (x ∘ exchange (hit c)) (y ∘ exchange (hit c)) j
  norm z := ((g.suffix c).norm _).trans (reindex _ _ (g.permutation c) z)

def Gate.edit [LE R] (d : Law R C) : Edit R where
  Idx := Register g.Work A g.Value g.zero t
  Out := g.Out
  Coin := C
  Addr := A
  xs := g.xs
  ys := g.ys
  d := d
  x i := withFresh g.zero g.state i.work i.live i.spare
  unit := g.unit
  cells := Register.cells
  hit := hit
  left := g.suffix
  right := g.swapped
  accept := g.accept
  agree c z off := congrArg (g.suffix c).run (unchanged (hit c) z off).symm

private theorem path (xs : List A) : Reachable A xs.length xs := by
  induction xs with
  | nil => exact .initial
  | cons a xs ih => exact .query a ih (List.Sublist.refl _)

theorem Gate.sparse [LE R] (d : Law R C) (i : (g.edit d).Idx) :
    ∃ s, s ≤ t ∧ Reachable A s ((g.edit d).cells i) :=
  ⟨_,Register.bound i,path _⟩

end
end Fastpq.Security.RawSwap
