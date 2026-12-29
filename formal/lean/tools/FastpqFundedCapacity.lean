import FastpqFundedWalk

/-! A successful key assignment fits the 32-bit path space regardless
of the configured key limit. Count the distinct input keys against all
possible addresses using the table's reverse lookup. -/
namespace Fastpq.Security.FundedCapacity
open NoritoProof (Bytes)
open FundedIntervals (Table Valid)
open FundedDictionary (ordered build)
set_option maxHeartbeats 850000

private theorem count {keys : List Bytes} {slots : List Nat} {t : Table}
    (unique : keys.Nodup) (covered : ∀ k ∈ keys, ∃ p ∈ slots, t.raw p = some k) :
    keys.length ≤ slots.length := by
  induction keys generalizing slots with
  | nil => exact Nat.zero_le _
  | cons x xs ih =>
    obtain ⟨fresh,rest⟩ := List.nodup_cons.mp unique
    obtain ⟨p,mem,atP⟩ := covered x (by simp)
    have tail : xs.length ≤ (slots.erase p).length := by
      apply ih rest
      intro k hk
      obtain ⟨q,member,atQ⟩ := covered k (List.mem_cons_of_mem x hk)
      have ne : q ≠ p := by
        rintro rfl
        have eq : k = x := Option.some.inj (atQ.symm.trans atP)
        exact fresh (eq ▸ hk)
      exact ⟨q,(List.mem_erase_of_ne ne).mpr member,atQ⟩
    rw [List.length_erase_of_mem mem] at tail
    have positive := List.length_pos_of_mem mem
    rw [List.length_cons]
    omega

theorem size {rows maxKeys maxSteps tab} (ok : build rows maxKeys maxSteps = some tab) :
    (ordered rows).length ≤ 2^32 := by
  obtain ⟨valid,seen⟩ := FundedDictionary.built ok
  have unique : (ordered rows).Nodup := FundedWalk.distinct _
  have covered : ∀ k ∈ ordered rows, ∃ p ∈ List.range (2^32), tab.raw p = some k := by
    intro k member
    have original : k ∈ rows := by simpa [ordered] using member
    obtain ⟨p,h⟩ := Option.isSome_iff_exists.mp ((seen k).mpr original)
    have atP := (valid.inverse k p).mp h
    obtain ⟨lo,hi,_⟩ := valid.extent p k atP
    exact ⟨p,List.mem_range.mpr (Nat.lt_succ_of_le (Nat.le_trans lo hi)),atP⟩
  have bound := count unique covered
  rw [List.length_range] at bound
  exact bound

end Fastpq.Security.FundedCapacity
