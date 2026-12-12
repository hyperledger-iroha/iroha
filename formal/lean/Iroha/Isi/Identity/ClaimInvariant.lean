import Iroha.Isi.Identity.Claim

/-! An identifier belongs to at most one account, in every reachable state. -/

namespace Iroha.Isi.Identity
open Iroha.Isi.Nexus

structure Consistent (s : State) : Prop where
  claim : ∀ o c, s.claims.get o = some c → c.opaqueId = o ∧
    ∃ r, s.accounts c.account = some r ∧ r.uaid = some c.uaid ∧ o ∈ r.opaques
  listed : ∀ b r o, s.accounts b = some r → o ∈ r.opaques →
    ∃ u, r.uaid = some u ∧ s.opaqueUaids.get o = some u
  uaid : ∀ a b r q u, s.accounts a = some r → s.accounts b = some q →
    r.uaid = some u → q.uaid = some u → a = b

/-- Two accounts never list the same identifier. -/
theorem Consistent.exclusive {s : State} (h : Consistent s) {a b : AccountId} {r q : Account} {o : Nat}
    (ha : s.accounts a = some r) (hb : s.accounts b = some q) (ho : o ∈ r.opaques)
    (ho' : o ∈ q.opaques) : a = b := by
  obtain ⟨u, hu, hx⟩ := h.listed a r o ha ho
  obtain ⟨v, hv, hy⟩ := h.listed b q o hb ho'
  rw [hx] at hy; cases hy
  exact h.uaid a b r q u ha hb hu hv

theorem unbind_consistent {s : State} {o : Nat} {c : Claim} {r : Account} (h : Consistent s)
    (hc : s.claims.get o = some c) (hr : s.accounts c.account = some r) :
    Consistent (s.unbind o c.account r) := by
  obtain ⟨_, r', hr', hu, ho⟩ := h.claim o c hc
  rw [hr] at hr'; cases hr'
  have acc : ∀ b, (s.unbind o c.account r).accounts b =
      if b = c.account then some (r.drop o) else s.accounts b := fun _ => rfl
  have gone : ∀ b q, (s.unbind o c.account r).accounts b = some q → o ∉ q.opaques := by
    intro b q hb
    rw [acc] at hb
    split at hb
    · cases hb; simp [Account.drop]
    · rename_i hne
      exact fun hm => hne (h.exclusive hb hr hm ho)
  have keep : ∀ b q, (s.unbind o c.account r).accounts b = some q → ∃ p, s.accounts b = some p ∧
      p.uaid = q.uaid ∧ ∀ x ∈ q.opaques, x ∈ p.opaques := by
    intro b q hb
    rw [acc] at hb
    split at hb
    · rename_i he
      cases hb
      exact ⟨r, he ▸ hr, rfl, fun x hx => (List.mem_filter.1 hx).1⟩
    · exact ⟨q, hb, rfl, fun x hx => hx⟩
  refine ⟨?_, ?_, ?_⟩
  · intro x d hx
    have hx : (s.claims.del o).get x = some d := hx
    rw [Table.get_del] at hx
    split at hx
    · cases hx
    · rename_i hne
      obtain ⟨h1, q, hq, h2, h3⟩ := h.claim x d hx
      refine ⟨h1, ?_⟩
      rw [acc]
      split
      · rename_i he
        rw [he, hr] at hq; cases hq
        exact ⟨_, rfl, h2, List.mem_filter.2 ⟨h3, by simpa using fun e => hne e.symm⟩⟩
      · exact ⟨q, hq, h2, h3⟩
  · intro b q x hb hx
    obtain ⟨p, hp, hu', hsub⟩ := keep b q hb
    obtain ⟨u, h1, h2⟩ := h.listed b p x hp (hsub x hx)
    have hne : o ≠ x := fun e => gone b q hb (e ▸ hx)
    exact ⟨u, hu' ▸ h1, by simp [State.unbind, State.setAccount, hne, h2]⟩
  · intro a b q q' u ha hb h1 h2
    obtain ⟨p, hp, hu1, _⟩ := keep a q ha
    obtain ⟨p', hp', hu2, _⟩ := keep b q' hb
    exact h.uaid a b p p' u hp hp' (hu1.trans h1) (hu2.trans h2)

theorem evict_consistent {s t : State} {o : Nat} (h : Consistent s) (he : s.evict o = some t) :
    Consistent t ∧ (∀ b, (s.accounts b).map (·.uaid) = (t.accounts b).map (·.uaid)) := by
  unfold State.evict at he
  split at he
  · cases he; exact ⟨h, fun _ => rfl⟩
  · rename_i c hc
    split at he
    · rw [Option.map_eq_some_iff] at he
      obtain ⟨r, hr, rfl⟩ := he
      refine ⟨unbind_consistent h hc hr, fun b => ?_⟩
      show _ = Option.map _ (if b = c.account then some (r.drop o) else s.accounts b)
      split
      · rename_i e; rw [e, hr]; rfl
      · rfl
    · cases he; exact ⟨h, fun _ => rfl⟩

theorem bind_consistent {s : State} {b : AccountId} {q : Account} {u : Nat} {r : Receipt}
    (h : Consistent s) (hq : s.accounts b = some q) (hu : q.uaid = some u)
    (hf : (freeGuards s b u r).hold) : Consistent (s.bindId b q u r) := by
  have hx : ∀ v, s.opaqueUaids.get r.opaqueId = some v → v = u := by
    intro v hv
    have := hf.nth 0 rfl
    rw [hv] at this
    simpa using this
  have acc : ∀ a, (s.bindId b q u r).accounts a =
      if a = b then some (q.add r.opaqueId) else s.accounts a := fun _ => rfl
  have huaid : (q.add r.opaqueId).uaid = q.uaid := by unfold Account.add; split <;> rfl
  have hmem : ∀ x, x ∈ (q.add r.opaqueId).opaques ↔ x ∈ q.opaques ∨ x = r.opaqueId := by
    intro x
    unfold Account.add
    split
    · rename_i hm
      have hm : r.opaqueId ∈ q.opaques := by simpa using hm
      exact ⟨Or.inl, fun e => e.elim id (fun e => e ▸ hm)⟩
    · simp
  refine ⟨?_, ?_, ?_⟩
  · intro x d hd
    have hd : (s.claims.put r.opaqueId (r.claim b u)).get x = some d := hd
    rw [Table.get_put] at hd
    split at hd
    · rename_i he
      cases hd
      refine ⟨he, q.add r.opaqueId, ?_, ?_, ?_⟩
      · show (if b = b then _ else _) = _; simp
      · rw [huaid]; exact hu
      · exact (hmem x).2 (Or.inr he.symm)
    · obtain ⟨h1, p, hp, h2, h3⟩ := h.claim x d hd
      refine ⟨h1, ?_⟩
      rw [acc]
      split
      · rename_i he
        rw [he, hq] at hp; cases hp
        exact ⟨_, rfl, huaid.trans h2, (hmem x).2 (Or.inl h3)⟩
      · exact ⟨p, hp, h2, h3⟩
  · intro a p x ha hm
    have hget : (s.bindId b q u r).opaqueUaids.get x =
        if r.opaqueId = x then some u else s.opaqueUaids.get x := by simp [State.bindId]
    rw [hget]
    rw [acc] at ha
    split at ha
    · cases ha
      refine ⟨u, huaid.trans hu, ?_⟩
      rcases (hmem x).1 hm with hm | hm
      · obtain ⟨v, hv, hy⟩ := h.listed b q x hq hm
        rw [hu] at hv; cases hv
        split
        · rfl
        · exact hy
      · simp [hm]
    · obtain ⟨v, hv, hy⟩ := h.listed a p x ha hm
      refine ⟨v, hv, ?_⟩
      split
      · rename_i he
        rw [he] at hx
        rw [hx v hy]
      · exact hy
  · intro a c p p' v ha hc h1 h2
    rw [acc] at ha hc
    split at ha <;> split at hc
    · rename_i e1 e2; rw [e1, e2]
    · rename_i e1 _
      cases ha
      rw [e1]
      exact h.uaid b c q p' v hq hc (huaid ▸ h1) h2
    · rename_i _ e2
      cases hc
      rw [e2]
      exact h.uaid a b p q v ha hq h1 (huaid ▸ h2)
    · exact h.uaid a c p p' v ha hc h1 h2

theorem Bound.consistent {b r} {w w' : W} (h : Consistent w.fam) (hb : Bound b r w w') :
    Consistent w'.fam := by
  obtain ⟨q, hq, u, hu, _, s, hs, hf, q', hq', rfl⟩ := hb
  obtain ⟨h', hacc⟩ := evict_consistent h hs
  have := hacc b
  rw [hq, hq'] at this
  simp only [Option.map_some, Option.some.injEq] at this
  exact bind_consistent h' hq' (this ▸ hu) hf

theorem ClaimId.consistent {C a b r} {w w' : W} (hc : Consistent w.fam)
    (h : (ClaimId.exec C a b r).run w = .ok ((), w')) : Consistent w'.fam := by
  obtain ⟨_, _, _, _, _, hb⟩ := (ClaimId.ok_iff ..).1 h
  exact hb.consistent hc

theorem Revoke.consistent {a p o} {w w' : W} (hc : Consistent w.fam)
    (h : (Revoke.exec a p o).run w = .ok ((), w')) : Consistent w'.fam := by
  obtain ⟨c, hcl, _, _, r, hr, rfl⟩ := (Revoke.ok_iff ..).1 h
  exact unbind_consistent hc hcl hr

/-- A successful claim records exactly this account as the holder of the identifier. -/
theorem ClaimId.holder {C a b r} {w w' : W} (h : (ClaimId.exec C a b r).run w = .ok ((), w')) :
    ∃ u, w'.fam.claims.get r.opaqueId = some (r.claim b u) ∧ w'.fam.opaqueUaids.get r.opaqueId = some u := by
  obtain ⟨_, _, _, _, _, q, _, u, _, _, s, _, _, q', _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨u, by simp [State.bindId], by simp [State.bindId]⟩

/-- While a claim of another account is unexpired, the identifier cannot be claimed. -/
theorem ClaimId.exclusive {C a b r c} {w w' : W} (hc : w.fam.claims.get r.opaqueId = some c)
    (hl : c.expires.all (fun e => decide (w.fam.nowMs < e)) = true) (hne : c.account ≠ b) :
    (ClaimId.exec C a b r).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, _, _, q, _, u, _, _, s, hs, hf, _⟩ := (ok_iff ..).1 h
  unfold State.evict at hs
  rw [hc] at hs
  have : c.expires.any (fun e => decide (e ≤ w.fam.nowMs)) = false := by
    cases he : c.expires with
    | none => rfl
    | some e => rw [he] at hl; simp at hl ⊢; exact hl
  simp only [this, Bool.false_eq_true, if_false, Option.some.injEq] at hs
  subst hs
  have := hf.nth 1 rfl
  rw [hc] at this
  simp [hne] at this

end Iroha.Isi.Identity
