import Count

namespace Hider
variable {S C : Type} [DecidableEq S] [DecidableEq C]

/-- Count selected seeds by injectively encoding them in a finite set. -/
theorem inject_count (ss : List S) (cs : List C) (hs : full ss) (hc : full cs)
    (f : S → Int) (bit : ∀ s, f s = 0 ∨ f s = 1) (g : S → C)
    (inj : ∀ s t, f s = 1 → f t = 1 → g s = g t → s = t) :
    total ss f ≤ size cs := by
  have col (c : C) : total ss (fun s => f s * hit (g s) c) ≤ 1 := by
    by_cases p : ∃ a, f a = 1 ∧ g a = c
    · obtain ⟨a,ha,ga⟩ := p
      rw [← hs a]
      apply mono
      intro s
      by_cases q : g s = c
      · rcases bit s with h|h
        · simp only [h,Int.zero_mul]
          unfold hit
          split <;> decide
        · have e := inj a s ha h (ga.trans q.symm)
          simp [e, hit, h, q]
      · simp only [hit, if_neg q, Int.mul_zero]
        split <;> decide
    · have eq (s : S) : f s * hit (g s) c = 0 := by
        rcases bit s with h|h
        · simp [h]
        · have : g s ≠ c := fun he => p ⟨s,h,he⟩
          simp [hit,this]
      rw [sum_eq ss eq,const]
      simp
  have r := mono cs _ _ col
  rw [swap] at r
  unfold full at hc
  simpa only [scale,hc,Int.mul_one,const] using r

end Hider
