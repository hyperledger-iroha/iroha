import Iroha.Isi.Amx.Backing

/-! Settlement preserves custody solvency. Changes to the policy for new payments
cannot veto the certified outcome of a funded obligation. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-- A settlement removes exactly the closed escrow from custody. -/
theorem settle_solvent {ctx : PCtx A} {a : SettleArgs} {w v : World (PState A)} {base : AssetKey → Nat}
    (hk : ctx.kernel.Clean ctx.custody) (hS : Solvent ctx.custody base w)
    (h : (settle ctx a).run w = .ok ((), v)) : Solvent ctx.custody base v := by
  have hm := settle_moves (W := fun _ => True) hS.books (fun _ _ _ _ _ => trivial) h
  obtain ⟨p, d, m, hs, hr, rfl⟩ := settle_ok.1 h
  have hpart := (original_some hs.participant).1
  have hold : escrowsOf w.fam = p.escrows := by simp [escrowsOf, hpart]
  have hnew : escrowsOf (settledState m.fam p d a.proof.block.height) =
      if (p.entry d.tx).isSome ∧ closes p d.tx = true then
        p.escrows.map fun s => if s.tx = d.tx then { s with settled := some d.outcome } else s
      else p.escrows := by
    simp only [escrowsOf, settledState, settledNext, Option.elim_some, Participant.observe, settledRaw]
    cases he : p.entry d.tx with
    | none => simp
    | some e => simp
  have hcl : closes p d.tx = true → (p.entry d.tx).isSome := by
    intro hc
    unfold closes at hc
    cases he : p.entry d.tx with
    | none => simp [he] at hc
    | some e => rfl
  refine ⟨hm.books, fun s hs' => ?_, fun q hq => ?_, fun k hkc => ?_⟩
  · rw [hnew] at hs'
    have old : ∀ s ∈ p.escrows, s.custody = ctx.custody ∧ s.leg.source.account ≠ ctx.custody ∧
        s.leg.destination ≠ ctx.custody := fun s h => hS.legs s (by rw [hold]; exact h)
    split at hs'
    · obtain ⟨x, hx, rfl⟩ := List.mem_map.1 hs'
      have := old x hx
      split <;> exact this
    · exact old s hs'
  · simp only [settledState, Option.some.injEq] at hq
    subst hq
    have : (settledNext p d a.proof.block.height).custody = p.custody := by
      simp only [settledNext, Participant.observe, settledRaw]
      cases p.entry d.tx <;> rfl
    rw [this]; exact hS.owner p hpart
  · rw [hnew]
    rcases hr with ⟨hc, rfl⟩ | ⟨hc, s, hs', hmatch, t, ht, a, ledger, _, hf, rfl⟩
    · rw [if_neg (by simp [hc]), ← hold]
      exact hS.backed k hkc
    · rw [if_pos ⟨hcl hc, hc⟩]
      have hmem : s ∈ p.escrows ∧ s.tx = d.tx :=
        ⟨List.mem_of_find?_eq_some hs', by simpa using List.find?_some hs'⟩
      obtain ⟨l1, l2, l3⟩ := hS.legs s (by rw [hold]; exact hmem.1)
      have hunset : s.settled = none := by
        simp only [escrowMatches, Bool.and_eq_true, Option.isNone_iff_eq_none] at hmatch
        exact hmatch.1.1.1.1
      have hdst : (releaseMove s d.outcome).2.1.account ≠ ctx.custody := by
        simp only [releaseMove]
        split <;> assumption
      have hsrc : (releaseMove s d.outcome).1.account = ctx.custody := l1
      have hne : (releaseMove s d.outcome).1 ≠ (releaseMove s d.outcome).2.1 :=
        fun e => hdst (by rw [← e]; exact hsrc)
      have ha := (transferred_amount hk ht hne hkc).2
      have hkd : k ≠ (releaseMove s d.outcome).2.1 := fun e => hdst (by rw [← e]; exact hkc)
      have hcl' := openTotal_close (k := k) (o := d.outcome)
        (by rw [← hold]; exact hS.books.distinct) hmem.1 hunset
      rw [hmem.2] at hcl'
      have hb := hS.backed k hkc
      rw [hold] at hb
      show ledger.amount k = _
      rw [fee_posted_amount hf, ha, if_neg hkd]
      by_cases hkk : k = (releaseMove s d.outcome).1
      · rw [if_pos hkk, if_pos hkk, Nat.sub_sub, release_sum]
        have e1 : custodyOf s.custody s.leg = k := hkk.symm
        rw [if_pos e1] at hcl'
        omega
      · rw [if_neg hkk, if_neg hkk]
        have e1 : ¬ custodyOf s.custody s.leg = k := fun e => hkk e.symm
        rw [if_neg e1] at hcl'
        unfold FeePosted at hf
        dsimp only at hf
        split at hf
        · rename_i hz
          simp only [hz, Nat.add_zero, ite_self]
          omega
        · have hkt : k ≠ (feeMove s d.outcome).2.1 :=
            fun e => hf.1 (by rw [← e, hkc, l1])
          rw [if_neg hkt]
          omega

/-- Custody always covers the open escrows. -/
theorem Solvent.covers {custody : AccountId} {base : AssetKey → Nat} {w : World (PState A)}
    (h : Solvent custody base w) {k : AssetKey} (hk : k.account = custody) :
    openTotal k (escrowsOf w.fam) ≤ w.ledger.amount k := by
  rw [h.backed k hk]; omega

/-- For fixed fees, transcript and ledger, changing every admission check for new
payments preserves settlement success and the entire resulting participant world. -/
theorem settle_policy_independent (ctx : PCtx A) (policy : PKernel A) (a : SettleArgs)
    (w v : World (PState A)) :
    let next := { ctx with kernel := { ctx.kernel with
      supported := policy.supported
      projected := policy.projected
      delivery := policy.delivery
      fundingAllowed := policy.fundingAllowed } }
    (settle next a).run w = .ok ((), v) ↔ (settle ctx a).run w = .ok ((), v) := by
  dsimp only
  rw [settle_ok, settle_ok]
  constructor <;> rintro ⟨p, d, m, hs, hr, hv⟩ <;>
    exact ⟨p, d, m, ⟨hs.cohort, hs.participant, hs.decision, hs.guards, hs.graph⟩, hr, hv⟩

end Iroha.Isi.Amx
