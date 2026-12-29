import Iroha.Isi.Game.ClaimPayout

/-! The family invariant: every session's custody balance equals its liability; before the end the
liability is the sum of the stakes, afterwards it is the unpaid part of immutable awards whose sum
is the pot; custody accounts are exclusive. -/

namespace Iroha.Isi.Game
variable {caller : AccountId} {entryPolicy : EntryPolicy}
variable {A : Type}

/-- Accounting of one session record. -/
structure Accounted (s : Session) : Prop where
  active : s.phase.closed = false → s.claims = [] ∧ s.liability = s.players.length * s.stake
  closed : s.phase.closed = true →
    (s.claims.map (·.remaining)).sum = s.liability ∧
    (s.claims.map (·.amount)).sum = s.players.length * s.stake ∧
    (∀ c ∈ s.claims, c.remaining ≤ c.amount) ∧ (s.claims.map (·.slot)).Nodup

/-- Identity and custody of one stored record. -/
structure Rooted (c : Crypto) (net : Nat) (f : State A) (i : Nat) (s : Session) : Prop where
  id : s.id = i
  custody : s.custody = c.custody net s.id s.asset
  index : f.custodyOf s.custody = some s.id

structure Sound (c : Crypto) (net : Nat) (w : World (State A)) : Prop where
  rooted : ∀ i s, w.fam.sessions i = some s → Rooted c net w.fam i s
  accounted : ∀ i s, w.fam.sessions i = some s → Accounted s
  backed : ∀ i s, w.fam.sessions i = some s → w.ledger.amount (custodyKey s) = s.liability

/-- Maintenance charges never debit or credit a derived game custody account. The asset family
charges only accounts enrolled in retail maintenance; a custody account has no signing key and is
never enrolled. -/
def Kernel.Clean (k : Kernel A) (c : Crypto) (net : Nat) : Prop :=
  ∀ a l ms, ∀ m ∈ (k.settle a l ms).1, ∀ i d,
    m.1.account ≠ c.custody net i d ∧ m.2.1.account ≠ c.custody net i d

/-- Distinct sessions have distinct custody keys. -/
theorem Sound.custody_distinct {c : Crypto} {net : Nat} {w : World (State A)}
    (h : Sound c net w) {i j : Nat} {s t : Session} (hs : w.fam.sessions i = some s)
    (ht : w.fam.sessions j = some t) (he : custodyKey s = custodyKey t) : i = j := by
  have a := h.rooted i s hs
  have b := h.rooted j t ht
  have hc : s.custody = t.custody := congrArg AssetKey.account he
  have := a.index
  rw [hc, b.index, Option.some.injEq, a.id, b.id] at this
  exact this.symm

/-- Saving a rooted successor of a stored session. -/
theorem Sound.store {c : Crypto} {net : Nat} {w m : World (State A)} (h : Sound c net w)
    {s t : Session} (hs : w.fam.sessions s.id = some s)
    (hf : m.fam.sessions = w.fam.sessions) (hi : m.fam.custodyOf = w.fam.custodyOf)
    (hid : t.id = s.id) (hc : t.custody = s.custody) (ha : t.asset = s.asset) (hacc : Accounted t)
    (hb : m.ledger.amount (custodyKey s) = t.liability)
    (ho : ∀ j u, w.fam.sessions j = some u → j ≠ s.id →
      m.ledger.amount (custodyKey u) = w.ledger.amount (custodyKey u)) :
    Sound c net { m with fam := stored m.fam t } := by
  have hr := h.rooted _ _ hs
  have hk : custodyKey t = custodyKey s := by simp [custodyKey, hc, ha]
  have look : ∀ j u, (stored m.fam t).sessions j = some u →
      (j = s.id ∧ u = t) ∨ (j ≠ s.id ∧ w.fam.sessions j = some u) := by
    intro j u hu
    simp only [stored, hid] at hu
    by_cases hj : j = s.id
    · subst hj; rw [put_at, Option.some.injEq] at hu; exact .inl ⟨rfl, hu.symm⟩
    · rw [put_other _ _ hj, hf] at hu; exact .inr ⟨hj, hu⟩
  refine ⟨fun j u hu => ?_, fun j u hu => ?_, fun j u hu => ?_⟩
  · rcases look j u hu with ⟨rfl, rfl⟩ | ⟨hj, hu'⟩
    · refine ⟨hid, ?_, ?_⟩
      · rw [hc, hid, ha]; exact hr.custody
      · simp [stored]
    · have hu₀ := h.rooted j u hu'
      refine ⟨hu₀.id, hu₀.custody, ?_⟩
      by_cases he : u.custody = t.custody
      · have := hu₀.index
        rw [he, hc, hr.index, Option.some.injEq] at this
        exact absurd (this.trans hu₀.id) (fun x => hj x.symm)
      · simp only [stored]
        rw [put_other _ _ he, hi]
        exact hu₀.index
  · rcases look j u hu with ⟨_, rfl⟩ | ⟨_, hu'⟩
    · exact hacc
    · exact h.accounted j u hu'
  · rcases look j u hu with ⟨_, rfl⟩ | ⟨hj, hu'⟩
    · show m.ledger.amount (custodyKey _) = _
      rw [hk]; exact hb
    · show m.ledger.amount (custodyKey u) = _
      rw [ho j u hu' hj]; exact h.backed j u hu'

/-- Handlers that change neither balances, players, stakes, liability nor claims. -/
theorem Sound.store_free {c : Crypto} {net : Nat} {w m : World (State A)} (h : Sound c net w)
    {s t : Session} (hs : w.fam.sessions s.id = some s)
    (hf : m.fam.sessions = w.fam.sessions) (hi : m.fam.custodyOf = w.fam.custodyOf)
    (hl : m.ledger.bal = w.ledger.bal)
    (hid : t.id = s.id) (hc : t.custody = s.custody) (ha : t.asset = s.asset)
    (hst : t.stake = s.stake) (hlb : t.liability = s.liability) (hcl : t.claims = s.claims)
    (hp : t.players.length = s.players.length) (hph : t.phase.closed = s.phase.closed) :
    Sound c net { m with fam := stored m.fam t } := by
  have am : ∀ k, m.ledger.amount k = w.ledger.amount k := fun k => by simp [Ledger.amount, hl]
  have ac := h.accounted _ _ hs
  refine h.store hs hf hi hid hc ha ⟨?_, ?_⟩ ?_ (fun _ _ _ _ => am _)
  · intro x; rw [hph] at x; have := ac.active x; rw [hcl, hlb, hst, hp]; exact this
  · intro x; rw [hph] at x; have := ac.closed x; rw [hcl, hlb, hst, hp]; exact this
  · rw [am, hlb]; exact h.backed _ _ hs

/-! ## Custody arithmetic of movements -/

/-- Debits from one key to other keys. -/
theorem replay_debits {ms : List Move} {l l' : Ledger} {k : AssetKey}
    (h : replay (ms.map moveEvent) l = .ok l') (hk : ∀ m ∈ ms, m.1 = k ∧ m.2.1 ≠ k) :
    l'.amount k + (ms.map (·.2.2)).sum = l.amount k := by
  induction ms generalizing l with
  | nil => simp [replay] at h; simp [h]
  | cons m ms ih =>
    simp only [List.map_cons, replay, moveEvent, LedgerEvent.apply] at h
    cases hm : l.move m.1 m.2.1 m.2.2 with
    | error e => rw [hm] at h; cases h
    | ok l₁ =>
      rw [hm] at h
      have := ih h (fun x hx => hk x (by simp [hx]))
      obtain ⟨_, hle, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
      obtain ⟨e1, e2⟩ := hk m (by simp)
      have hne : ¬ m.1 = m.2.1 := fun e => e2 (e ▸ e1)
      have hk' := ham k
      rw [if_neg hne, if_pos e1.symm] at hk'
      rw [e1] at hk' hle
      simp only [List.map_cons, List.sum_cons]
      omega

/-- The preparation phase leaves every custody balance alone. -/
theorem Movement.prepared {c : Crypto} {k : Kernel A} {net h time : Nat} {p : Purpose}
    {who : AccountId} {id : Nat} {legs : List Move} {w w' : World (State A)} {b : Bool}
    (hk : k.Clean c net) (hm : Movement ⟨h, time, net, c, k, caller, entryPolicy⟩ p who id legs w b w') :
    ∃ s l₁, w.fam.sessions id = some s ∧
      Passed (capability ⟨h, time, net, c, k, caller, entryPolicy⟩ w.ledger s p who legs) ∧
      (∀ i d, l₁.amount ⟨c.custody net i d, d, .global⟩ =
        w.ledger.amount ⟨c.custody net i d, d, .global⟩) ∧
      ((b = true ∧ (∀ m ∈ legs, custodySafe w.fam p m = true) ∧
          replay (legs.map moveEvent) l₁ = .ok w'.ledger) ∨
       (b = false ∧ w'.ledger = l₁)) := by
  obtain ⟨s, l₁, hs, hc, hl, hcase⟩ := hm
  refine ⟨s, l₁, hs, hc, fun i d => ?_, ?_⟩
  · refine replay_moves_frame hl (fun m hm => ?_)
    have := hk _ _ _ m hm i d
    exact ⟨fun e => this.1 (by rw [e]), fun e => this.2 (by rw [e])⟩
  · rcases hcase with ⟨rfl, hd, _, l₂, h₂, rfl⟩ | ⟨rfl, _, _, rfl⟩
    · refine .inl ⟨rfl, ?_, h₂⟩
      simp only [deliverable, Bool.and_eq_true] at hd
      exact List.all_eq_true.1 hd.1.1
    · exact .inr ⟨rfl, rfl⟩

end Iroha.Isi.Game
