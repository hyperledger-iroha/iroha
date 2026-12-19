import Iroha.Isi.SorafsMarket.Moderation.Intake
import Iroha.Isi.SorafsMarket.Moderation.Panel
import Iroha.Isi.SorafsMarket.Moderation.Sortition
import Iroha.Isi.SorafsMarket.Moderation.Activate
import Iroha.Isi.SorafsMarket.Moderation.Ballot
import Iroha.Isi.SorafsMarket.Moderation.Finalize

/-!
# SoraFS moderation: bond custody solvency in every reachable state

For every balance, the sum of the unsettled challenge bonds it holds in escrow never exceeds it.
Together with `Challenge.close_split` and the terminal-decision theorems a bond is paid out exactly
once and in full.
-/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- Escrow covers the unsettled bonds. -/
def Solvent (w : World State) : Prop := ∀ k, w.fam.liability k ≤ w.ledger.amount k

/-- Maintenance charges never debit a balance that is escrow of a case or holds unsettled bonds. -/
def Safe (K : Kernel) (s : State) : Prop := ∀ k, (0 < s.liability k ∨
  ∃ key c, s.cases.get key = some c ∧ k = holding c.policy.asset c.policy.escrow) → K.Spares k

theorem challenge_get {s : State} {l k id c} (h : s.challenge l k id = some c) :
    s.challenges.get (k, id) = some c := by
  simp only [State.challenge, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨c', hc, _, _, _, _, _, _, rfl⟩ := h
  exact hc

theorem case_get {s : State} {k c} (h : s.case k = some c) : s.cases.get k = some c := by
  simp only [State.case, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨c', hc, _, _, rfl⟩ := h
  exact hc

/-- Closing an unsettled challenge releases exactly its bond from the liability. -/
theorem liability_close {s s' : State} {key id c d a now sl k}
    (hc : s.challenges.get (key, id) = some c) (hs : c.bond.settled.isNone = true)
    (he : s'.challenges = s.challenges.put (key, id) (c.close d a now sl)) :
    s'.liability k + (if c.escrowKey = k then c.bond.amount else 0) = s.liability k := by
  unfold State.liability
  rw [he]
  have h := Table.sum_put_old (owed k) s.challenges (key, id) c (c.close d a now sl) hc
  have h1 : owed k (key, id) (c.close d a now sl) = 0 := by
    unfold owed Challenge.close
    simp
  have h2 : owed k (key, id) c = if c.escrowKey = k then c.bond.amount else 0 := by
    unfold owed Challenge.escrowKey
    simp only [hs, true_and]
  omega

/-- A settlement together with the closed record keeps escrow solvent. -/
theorem Solvent.settle {w : World State} {l : Ledger} {z : Authz} {s' : State} {K c cs d key id d' a
    now sl} (hi : Solvent w) (hk : Safe K w.fam) (hc : w.fam.challenges.get (key, id) = some c)
    (hs : Settled K w.fam c cs d w.ledger l)
    (he : s'.challenges = w.fam.challenges.put (key, id) (c.close d' a now sl)) :
    Solvent ⟨l, z, s'⟩ := by
  intro k
  have h1 := liability_close (k := k) hc hs.1 he
  have h2 := hi k
  show s'.liability k ≤ l.amount k
  by_cases h0 : 0 < w.fam.liability k
  · have h3 := hs.debit k (hk k (Or.inl h0))
    omega
  · omega

theorem Solvent.raise {w w' : World State} {K b a r} (hi : Solvent w) (hk : Safe K w.fam)
    (h : (Raise.exec K b a r).run w = .ok ((), w')) : Solvent w' := by
  obtain ⟨_, _, _, _, _, _, _, _, k, hcase, _, hn, _, _, _, _, hb, l, hl, hkeep, s, hs, rfl⟩ :=
    (Raise.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  simp only [Raise.bondOk, Bool.and_eq_true, bne_iff_ne, ne_eq] at hb
  have hne : holding k.policy.asset a ≠ holding k.policy.asset k.policy.escrow :=
    fun e => hb.1.1.1.1 (congrArg AssetKey.account e)
  have hesc : K.Spares (holding k.policy.asset k.policy.escrow) :=
    hk _ (Or.inr ⟨r.key, k, case_get hcase, rfl⟩)
  intro y
  have hsum : (r.state b a w.fam k).liability y = w.fam.liability y +
      if holding k.policy.asset k.policy.escrow = y then k.policy.bond else 0 := by
    show Table.sum (owed y) (w.fam.challenges.put (r.key, r.id) (r.record b a k.policy)) = _
    rw [Table.sum_put_new _ _ _ _ hn]
    simp only [State.liability, owed, Raise.record, Option.isNone_none, true_and]
  show (r.state b a w.fam k).liability y ≤ l.amount y
  rw [hsum]
  have h2 := hi y
  by_cases hy : holding k.policy.asset k.policy.escrow = y
  · subst hy
    have := hl.credit hesc hne
    rw [if_pos rfl]; omega
  · rw [if_neg hy, Nat.add_zero]
    by_cases hsrc : holding k.policy.asset a = y
    · subst hsrc
      simp only [Raise.keeps, Bool.and_eq_true, decide_eq_true_eq] at hkeep
      exact hkeep.2
    · by_cases h0 : 0 < w.fam.liability y
      · have := hl.other (hk y (Or.inl h0)) hsrc
        omega
      · omega

theorem Solvent.resolve {w w' : World State} {K b a r} (hi : Solvent w) (hk : Safe K w.fam)
    (h : (Resolve.exec K b a r).run w = .ok ((), w')) : Solvent w' := by
  obtain ⟨_, _, _, _, _, _, p, _, k, _, _, c, hc, _, n, _, m, _, l, hl, sl, _, s, hs, rfl⟩ :=
    (Resolve.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  exact hi.settle hk (challenge_get hc) hl rfl

theorem Solvent.expire {w w' : World State} {K b a e} (hi : Solvent w) (hk : Safe K w.fam)
    (h : (Expire.exec K b a e).run w = .ok ((), w')) : Solvent w' := by
  obtain ⟨_, _, _, _, k, _, c, hc, hd⟩ := (Expire.ok_iff ..).1 h
  unfold Expire.Done at hd
  split at hd
  · rw [hd]; exact hi
  · exact hd.elim
  · obtain ⟨_, _, _, n, _, m, _, l, hl, s, hs, rfl⟩ := Expire.first_ok.1 hd
    obtain ⟨x, x', e', h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.settle hk (challenge_get hc) hl rfl

/-- One closed record written back. -/
def closeIn (s : State) (k : Key × Nat) (c : Challenge) : State :=
  { s with challenges := s.challenges.put k c }

theorem Solvent.sweep {K b a key} : ∀ {ids k k'} {w w' : World State}, Solvent w → Safe K w.fam →
    (sweep K b a key ids k).run w = .ok (k', w') → Solvent w'
  | [], k, k', w, w', hi, _, h => by
    simp only [Moderation.sweep, pure_ok_iff] at h
    obtain ⟨rfl, rfl⟩ := h
    exact hi
  | i :: t, k, k', w, w', hi, hk, h => by
    simp only [Moderation.sweep, bind_ok_iff, view_ok_iff, expect_ok_iff] at h
    obtain ⟨v, v0, ⟨e1, e2⟩, c, v1, ⟨hc, e3⟩, h⟩ := h
    rw [e3, e2] at h
    rw [e1] at hc
    by_cases hd : c.decision.isSome = true
    · rw [if_pos hd] at h
      exact Solvent.sweep hi hk h
    · rw [if_neg hd] at h
      simp only [bind_ok_iff, expireOne_ok, modifyFam_ok_iff] at h
      obtain ⟨r, v2, ⟨_, _, n, _, m, _, l, hl, hr, hv2⟩, _, v3, hv3, h⟩ := h
      rw [hv3, hr, hv2] at h
      refine Solvent.sweep (hi.settle hk (challenge_get hc) hl rfl) ?_ h
      intro y hy
      refine hk y ?_
      rcases hy with h0 | h0
      · refine Or.inl ?_
        have h0' : 0 < State.liability (closeIn w.fam (key, i) (c.close .expired a b.nowMs 0)) y := h0
        have := liability_close (s' := closeIn w.fam (key, i) (c.close .expired a b.nowMs 0))
          (k := y) (challenge_get hc) hl.1 rfl
        omega
      · exact Or.inr h0

theorem Solvent.finalize {w w' : World State} {K b a key} (hi : Solvent w) (hk : Safe K w.fam)
    (h : (Finalize.exec K b a key).run w = .ok ((), w')) : Solvent w' := by
  obtain ⟨_, _, _, _, p, _, _, k, _, _, _, _, k', m, hs, _, t, _, _, _, s, hf, rfl⟩ :=
    (Finalize.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hf
  have hm : Solvent m := by
    unfold Finalize.sweepIf at hs
    split at hs
    · simp only [pure_ok_iff] at hs
      obtain ⟨rfl, rfl⟩ := hs
      exact hi
    · exact hi.sweep hk hs
  intro y
  exact hm y

end Iroha.Isi.SorafsMarket.Moderation
