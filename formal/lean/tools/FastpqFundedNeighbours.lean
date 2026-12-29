import FastpqFundedMerge

/-! Search exactness for coalescing a vacant position. A predecessor only
joins from the left if its last occupied index is immediately before the
position. The successor search is inclusive, so vacancy rules out a span
starting at the position itself. Neither adjacency test wraps. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_paths.rs

namespace Fastpq.Security.FundedNeighbours
open FundedTree FundedMerge
open FundedSearch (predecessor successor pred_ok succ_ok pred_none succ_none)
open FundedIntervals (Table Valid upper)
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

variable {t : Tree} {a : Table} {p : Nat}

/-- No distinct interval can have its start inside another interval. -/
private theorem same {x y : Span} (cov : Covers t a) (mx : x ∈ items t) (my : y ∈ items t)
    (lo : x.lo ≤ y.lo) (hi : y.lo ≤ x.hi) : y = x := by
  have start_eq : y.lo = x.lo := by
    rcases cov.start y my with zero|gap
    · omega
    by_cases eq : y.lo = x.lo
    · exact eq
    exact False.elim ((cov.stop x mx (y.lo - 1) (by omega) (by omega)).1 gap)
  have xs := (cov.stop x mx y.lo lo hi).2
  have ys := (cov.stop y my y.lo (Nat.le_refl _) (cov.bounds y my).1).2
  exact (Span.mk.injEq ..).mpr ⟨start_eq,ys.symm.trans xs⟩

theorem left (cov : Covers t a) (_ok : Valid a) (_free : a.raw p = none) (x : Span) :
    before t p = some x ↔ x ∈ items t ∧ x.hi + 1 = p := by
  simp only [before,Option.filter_eq_some_iff,decide_eq_true_eq]
  constructor
  · rintro ⟨found,adj⟩
    exact ⟨(pred_ok cov.ordered found).1,adj⟩
  · rintro ⟨mem,adj⟩
    have lower := (cov.bounds x mem).1
    have good : x.lo < p ∨ false = true ∧ x.lo = p := .inl (by omega)
    refine ⟨?_,adj⟩
    cases eq : predecessor t p false with
    | none => exact False.elim ((pred_none cov.ordered).mp eq x mem good)
    | some y =>
      obtain ⟨item,lt,best⟩ := pred_ok cov.ordered eq
      have bound : y.lo < p := by simpa using lt
      exact congrArg some (same cov mem item (best x mem good) (by omega))

theorem right (cov : Covers t a) (_ok : Valid a) (free : a.raw p = none) (x : Span) :
    after t p = some x ↔ x ∈ items t ∧ p + 1 = x.lo := by
  simp only [after,Option.filter_eq_some_iff,decide_eq_true_eq]
  constructor
  · rintro ⟨found,adj⟩
    exact ⟨(succ_ok cov.ordered found).1,adj⟩
  · rintro ⟨mem,adj⟩
    have good : p ≤ x.lo := by omega
    refine ⟨?_,adj⟩
    cases eq : successor t p with
    | none => exact False.elim ((succ_none cov.ordered).mp eq x mem good)
    | some y =>
      obtain ⟨item,le,best⟩ := succ_ok cov.ordered eq
      have bound := best x mem good
      have fresh : y.lo ≠ p := by
        intro sameStart
        have occupied := (cov.stop y item y.lo (Nat.le_refl _) (cov.bounds y item).1).1
        exact occupied (sameStart.symm ▸ free)
      exact congrArg some (same cov mem item (by omega)
        (Nat.le_trans bound (cov.bounds x mem).1))

theorem start (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    (merged t p).lo ≤ p ∧ ((merged t p).lo = 0 ∨ a.raw ((merged t p).lo - 1) = none) := by
  cases prev : before t p with
  | some x =>
    obtain ⟨mem,edge⟩ := (left cov ok free x).mp prev
    have lo := (cov.bounds x mem).1
    simp only [merged,prev,Option.map_some,Option.getD_some]
    exact ⟨by omega,cov.start x mem⟩
  | none =>
    simp only [merged,prev,Option.map_none,Option.getD_none]
    refine ⟨Nat.le_refl _,?_⟩
    by_cases zero : p = 0
    · exact .inl zero
    right
    cases eq : a.raw (p - 1) with
    | none => rfl
    | some key =>
      obtain ⟨x,mem,lo,hi⟩ := cov.complete (p - 1) (by simp [eq])
      have below : ¬ p ≤ x.hi := fun h => (cov.stop x mem p (by omega) h).1 free
      have found := (left cov ok free x).mpr ⟨mem,by omega⟩
      rw [prev] at found
      contradiction

theorem finish (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    (merged t p).hi = upper a p := by
  cases next : after t p with
  | some x =>
    obtain ⟨mem,edge⟩ := (right cov ok free x).mp next
    have hi := (cov.bounds x mem).1
    obtain ⟨used,stop⟩ := cov.stop x mem (p+1) (by omega) (by omega)
    simp only [merged,next,Option.map_some,Option.getD_some,upper,used,↓reduceIte,stop]
  | none =>
    have vacant : a.raw (p + 1) = none := by
      cases eq : a.raw (p + 1) with
      | none => rfl
      | some key =>
        obtain ⟨x,mem,lo,hi⟩ := cov.complete (p + 1) (by simp [eq])
        have above : ¬ x.lo ≤ p := fun h => (cov.stop x mem p h (by omega)).1 free
        have found := (right cov ok free x).mpr ⟨mem,by omega⟩
        rw [next] at found
        contradiction
    simp [merged,next,upper,vacant]

end Fastpq.Security.FundedNeighbours
