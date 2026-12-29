import Money

/-!
Separate the local numerical transition from the lineage-adjusted
spendable balance. Guards here are trusted *only* for the arithmetic
lemmas. The verifier must still check the exact signed request, grant,
head, maps and history. The burn case models an existing conditional
fold result only. It is not a recommendation to admit an invalid credit.
-/
namespace Monetary

def nil : Word := ⟨0, by decide⟩

/-- Arithmetic part of the five experimental transitions. -/
inductive Act
  | bootstrap | load | send | receive | redeem

def localStep (a : Act) (old amount fee post grant : Word) : Prop :=
  match a with
  | .bootstrap => old = nil ∧ amount = nil ∧ fee = nil ∧ balanced old nil post nil nil
  | .load => amount = grant ∧ 0 < amount.val ∧ fee = nil ∧ balanced old amount post nil nil
  | .send => 0 < amount.val ∧ balanced old nil post amount fee
  | .receive => 0 < amount.val ∧ balanced old amount post nil nil
  | .redeem => 0 < amount.val ∧ fee = nil ∧ post = nil ∧ balanced old nil post amount nil

theorem bootZero (old amount fee post grant : Word)
    (h : localStep .bootstrap old amount fee post grant) : post = nil := by
  simp only [localStep,iff_sum] at h
  obtain ⟨rfl,_,_,h⟩ := h
  apply Fin.ext
  unfold nil at *
  simp at *
  exact h.symm

theorem exactGrant (old amount fee post grant : Word)
    (h : localStep .load old amount fee post grant) :
    post.val = old.val + grant.val ∧ 0 < grant.val ∧ fee = nil := by
  simp only [localStep,iff_sum] at h
  obtain ⟨rfl,pos,z,h⟩ := h
  refine ⟨?_,pos,z⟩
  simp [nil] at h
  exact h.symm

theorem exactExit (old amount fee post grant : Word)
    (h : localStep .redeem old amount fee post grant) :
    old = amount ∧ fee = nil ∧ post = nil := by
  simp only [localStep,iff_sum] at h
  obtain ⟨_,z,rfl,h⟩ := h
  refine ⟨Fin.ext ?_,z,rfl⟩
  simpa [nil] using h

/-- Both slots must be authenticated. The peer's Send and receiver's
    own successor bind *the same* amount and fee. -/
theorem twoParentConservation (payer payee amount fee debit credit gp gr : Word)
    (s : localStep .send payer amount fee debit gp)
    (r : localStep .receive payee amount fee credit gr) :
    payer.val + payee.val = debit.val + credit.val + fee.val ∧
    debit.val < payer.val ∧ payee.val < credit.val ∧
    amount.val + fee.val < 2^128 := by
  simp only [localStep,iff_sum,nil] at s r
  have bound := payer.isLt
  rw [← u128]
  omega

/-- An additional four-limb equation witnesses spendable headroom. -/
def canSpend (post burned : Word) : Prop := ∃ slack, balanced post nil slack burned nil

theorem available (post burned : Word) :
    canSpend post burned ↔ burned.val ≤ post.val := by
  unfold canSpend
  simp only [iff_sum,nil]
  constructor
  · rintro ⟨s,hs⟩
    omega
  · intro h
    have ht := post.isLt
    exact ⟨⟨post.val - burned.val,by omega⟩,by simp; omega⟩

/-- This arithmetic guard is for a value-releasing step consuming the
    authenticated lineage-adjusted burn total. post is still gross. -/
def spend (old amount fee post burned : Word) :=
  balanced old nil post amount fee ∧ canSpend post burned

theorem spendExact (old amount fee post burned : Word) :
    spend old amount fee post burned ↔
      old.val = post.val + amount.val + fee.val ∧
      burned.val + amount.val + fee.val ≤ old.val := by
  simp only [spend,iff_sum,available,nil]
  omega

/-- Generating the gross successor is possible iff spendable value covers
    the gross debit, in exact arithmetic without a wider field element. -/
theorem spendable (old amount fee burned : Word) :
    (∃ post, spend old amount fee post burned) ↔
      burned.val + amount.val + fee.val ≤ old.val := by
  simp only [spendExact]
  constructor
  · rintro ⟨_,_,h⟩
    exact h
  · intro h
    have ht := old.isLt
    exact ⟨⟨old.val - amount.val - fee.val,by omega⟩,by simp;omega,h⟩

/-- The spendable transition also forms the paired credit conservation
    law with independent inherited burn totals, if both parents are sound. -/
theorem spendablePair (payer payee amount fee debit credit bp br : Word)
    (s : spend payer amount fee debit bp)
    (r : balanced payee amount credit nil nil) (oldOK : br.val ≤ payee.val) :
    (payer.val - bp.val) + (payee.val - br.val) =
      (debit.val - bp.val) + (credit.val - br.val) + fee.val := by
  rw [spendExact] at s
  simp only [iff_sum,nil] at r
  omega

theorem containBurn (old amount post burned burned' : Word)
    (r : balanced old amount post nil nil)
    (b : balanced burned amount burned' nil nil) :
    post.val - burned'.val = old.val - burned.val := by
  simp only [iff_sum,nil] at r b
  omega

/-- A Load's charge is outside the funded principal. Unload's charge is
    split from its gross amount. Send fees stay in the reserve until paid. -/
theorem grossRedemption (gross online net old post burned : Word)
    (withdraw : spend old gross nil post burned)
    (split : balanced gross nil net online nil) :
    old.val - burned.val = (post.val - burned.val) + net.val + online.val ∧
    online.val ≤ gross.val := by
  simp only [spendExact,iff_sum,nil] at withdraw split
  omega

#print axioms bootZero
#print axioms exactGrant
#print axioms exactExit
#print axioms twoParentConservation
#print axioms available
#print axioms spendExact
#print axioms spendable
#print axioms spendablePair
#print axioms containBurn
#print axioms grossRedemption
end Monetary
