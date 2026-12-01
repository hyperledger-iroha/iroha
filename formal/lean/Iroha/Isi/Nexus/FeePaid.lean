import Iroha.Isi.Nexus.FeeState

/-! Balance effect of one checked movement, when no maintenance charge debits the key in question. -/

namespace Iroha.Isi.Nexus.Fee

/-- Movements that never debit `k` cannot lower its balance. -/
theorem replay_moves_ge {k : AssetKey} :
    ∀ {cs : List (AssetKey × AssetKey × Nat)} {l l' : Ledger}, (∀ c ∈ cs, c.1 ≠ k) →
      replay (moves cs) l = .ok l' → l.amount k ≤ l'.amount k
  | [], l, l', _, h => by cases h; exact Nat.le_refl _
  | c :: cs, l, l', hc, h => by
    obtain ⟨m, hm, hr⟩ := replay_cons_ok h
    refine Nat.le_trans ?_ (replay_moves_ge (fun x hx => hc x (List.mem_cons_of_mem _ hx)) hr)
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
    have hne : ¬ k = c.1 := fun e => hc c List.mem_cons_self e.symm
    have e := ham k
    by_cases h2 : c.1 = c.2.1
    · simp [h2] at e; omega
    · by_cases h3 : k = c.2.1
      · rw [if_neg h2, if_neg hne, if_pos h3, ← h3] at e; omega
      · rw [if_neg h2, if_neg hne, if_neg h3] at e; omega

theorem Paid.split {K : Kernel} {p s t q l a l' a'} (h : Paid K p s t q l a l' a') :
    ∃ cs m, K.step p l a s t q = some (cs, a') ∧ replay (moves cs) l = .ok m ∧
      m.move s t q = .ok l' := by
  obtain ⟨_, cs, hs, hr⟩ := h
  rw [replay_append] at hr
  cases hm : replay (moves cs) l with
  | error e => rw [hm] at hr; cases hr
  | ok m =>
    rw [hm] at hr
    obtain ⟨n, hn, he⟩ := replay_cons_ok hr
    cases he
    exact ⟨cs, m, hs, hm, hn⟩

/-- Receiving a payment raises the receiver's balance by at least the principal. -/
theorem Paid.credit {K : Kernel} {p s t q l a l' a'} (h : Paid K p s t q l a l' a')
    (hk : K.Spares t) (hne : s ≠ t) : l.amount t + q ≤ l'.amount t := by
  obtain ⟨cs, m, hs, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hk _ _ _ _ _ _ _ hs) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have : ¬ t = s := fun e => hne e.symm
  have e := ham t
  simp [hne, this] at e
  omega

/-- Paying out lowers the payer's balance by at most the principal. -/
theorem Paid.debit {K : Kernel} {p s t q l a l' a'} (h : Paid K p s t q l a l' a')
    (hk : K.Spares s) : l.amount s ≤ l'.amount s + q := by
  obtain ⟨cs, m, hs, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hk _ _ _ _ _ _ _ hs) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have e := ham s
  by_cases hst : s = t
  · rw [if_pos hst] at e; omega
  · rw [if_neg hst, if_pos rfl] at e; omega

/-- A payment from another balance cannot lower a spared balance. -/
theorem Paid.other {K : Kernel} {p s t k q l a l' a'} (h : Paid K p s t q l a l' a')
    (hk : K.Spares k) (hs : s ≠ k) : l.amount k ≤ l'.amount k := by
  obtain ⟨cs, m, hst, hm, hv⟩ := h.split
  have h1 := replay_moves_ge (hk _ _ _ _ _ _ _ hst) hm
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  have hne : ¬ k = s := fun e => hs e.symm
  have e := ham k
  by_cases h2 : s = t
  · rw [if_pos h2] at e; omega
  · by_cases h3 : k = t
    · rw [if_neg h2, if_neg hne, if_pos h3, ← h3] at e; omega
    · rw [if_neg h2, if_neg hne, if_neg h3] at e; omega

/-- The payer held the principal after its maintenance charges. -/
theorem Paid.held {K : Kernel} {p s t q l a l' a'} (h : Paid K p s t q l a l' a') :
    ∃ m : Ledger, q ≤ m.amount s ∧ m.account t.account = true := by
  obtain ⟨cs, m, _, _, hv⟩ := h.split
  obtain ⟨_, hle, _, hacc, _⟩ := Ledger.move_ok hv
  exact ⟨m, hle, hacc⟩

end Iroha.Isi.Nexus.Fee
