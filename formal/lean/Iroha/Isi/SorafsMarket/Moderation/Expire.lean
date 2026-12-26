import Iroha.Isi.SorafsMarket.Moderation.Challenge

/-! # SoraFS moderation: challenge expiry -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- `expire_pending_moderation_challenge`: case counters, one settlement and the closed record. -/
def expireOne (K : Kernel) (b : Block) (a : AccountId) (k : Case) (c : Challenge) :
    Prog State (Case × Challenge) := do
  require (k.spec.resolveBy < b.nowMs) .policy
  require c.decision.isNone .policy
  let n ← expect (subNat k.pending 1) .arithmetic
  let m ← expect (addMax u32Max k.expired 1) .arithmetic
  settle K c k .expired
  pure ({ k with pending := n, expired := m }, c.close .expired a b.nowMs 0)

theorem expireOne_ok {K b a k c} {w w' : World State} {r : Case × Challenge} :
    (expireOne K b a k c).run w = .ok (r, w') ↔
      k.spec.resolveBy < b.nowMs ∧ c.decision.isNone = true ∧
      ∃ n, subNat k.pending 1 = some n ∧ ∃ m, addMax u32Max k.expired 1 = some m ∧
      ∃ l, Settled K w.fam c k .expired w.ledger l ∧
      r = ({ k with pending := n, expired := m }, c.close .expired a b.nowMs 0) ∧
      w' = { w with ledger := l } := by
  simp only [expireOne, bind_ok_iff, require_ok_iff, expect_ok_iff, settle_ok, pure_ok_iff,
    decide_eq_true_eq]
  constructor
  · rintro ⟨_, _, ⟨h1, rfl⟩, _, _, ⟨h2, rfl⟩, n, _, ⟨h3, rfl⟩, m, _, ⟨h4, rfl⟩, _, _,
      ⟨l, h5, rfl⟩, h6, rfl⟩
    exact ⟨h1, h2, n, h3, m, h4, l, h5, h6, rfl⟩
  · rintro ⟨h1, h2, n, h3, m, h4, l, h5, h6, rfl⟩
    exact ⟨(), w, ⟨h1, rfl⟩, (), w, ⟨h2, rfl⟩, n, w, ⟨h3, rfl⟩, m, w, ⟨h4, rfl⟩, (), _,
      ⟨l, h5, rfl⟩, h6, rfl⟩

theorem expireOne_within {K b a k c} : (expireOne K b a k c).Within Effects.transfers := by
  unfold expireOne; effects [settle_within]

structure Expire where
  key : Key
  id : Nat

def Expire.state (e : Expire) (s : State) (k : Case) (c : Challenge) : State :=
  { s with challenges := s.challenges.put (e.key, e.id) c, cases := s.cases.put e.key k }

/-- The first expiry of a pending challenge. -/
def Expire.first (K : Kernel) (b : Block) (a : AccountId) (e : Expire) (k : Case) (c : Challenge) :
    Prog State Unit := do
  require (k.status != .finalized) .malformed
  let w ← view
  let r ← expireOne K b a k c
  let s ← expect ((e.state w.fam r.1 r.2).finish b some .resolved e.key a) .policy
  setFam s

theorem Expire.first_ok {K b a e k c} {w w' : World State} {u : Unit} :
    (Expire.first K b a e k c).run w = .ok (u, w') ↔
      (k.status != .finalized) = true ∧ k.spec.resolveBy < b.nowMs ∧ c.decision.isNone = true ∧
      ∃ n, subNat k.pending 1 = some n ∧ ∃ m, addMax u32Max k.expired 1 = some m ∧
      ∃ l, Settled K w.fam c k .expired w.ledger l ∧
      ∃ s, (e.state w.fam { k with pending := n, expired := m }
        (c.close .expired a b.nowMs 0)).finish b some .resolved e.key a = some s ∧
        w' = ⟨l, w.authz, s⟩ := by
  simp only [Expire.first, bind_ok_iff, require_ok_iff, expect_ok_iff, view_ok_iff, expireOne_ok,
    setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨h0, rfl⟩, _, _, ⟨rfl, rfl⟩, r, _, ⟨h1, h2, n, h3, m, h4, l, h5, rfl, rfl⟩, s, _,
      ⟨h7, rfl⟩, rfl⟩
    exact ⟨h0, h1, h2, n, h3, m, h4, l, h5, s, h7, rfl⟩
  · rintro ⟨h0, h1, h2, n, h3, m, h4, l, h5, s, h7, rfl⟩
    exact ⟨(), w, ⟨h0, rfl⟩, w, w, ⟨rfl, rfl⟩, _, _, ⟨h1, h2, n, h3, m, h4, l, h5, rfl, rfl⟩, s, _,
      ⟨h7, rfl⟩, rfl⟩

theorem Expire.first_within {K b a e k c} : (Expire.first K b a e k c).Within Effects.transfers := by
  unfold Expire.first; effects [expireOne_within]

def Expire.exec (K : Kernel) (b : Block) (a : AccountId) (e : Expire) : Prog State Unit := do
  let w ← view
  require (w.fam.op.idOk e.key.1 && w.fam.op.idOk e.key.2 && w.fam.op.idOk e.id) .malformed
  require (b.nowMs != 0) .policy
  let k ← expect (w.fam.case e.key) .notFound
  let c ← expect (w.fam.challenge w.ledger e.key e.id) .notFound
  match c.decision with
  | some (.expired, _, _) => pure ()
  | some _ => fail .policy
  | none => Expire.first K b a e k c

/-- An already expired challenge is a no-op; a decided one is refused; a pending one is settled. -/
def Expire.Done (K : Kernel) (b : Block) (a : AccountId) (e : Expire) (k : Case) (c : Challenge)
    (w w' : World State) : Prop :=
  match c.decision with
  | some (.expired, _, _) => w' = w
  | some _ => False
  | none => (Expire.first K b a e k c).run w = .ok ((), w')

theorem Expire.ok_iff (K b a e w w') : (Expire.exec K b a e).run w = .ok ((), w') ↔
    w.fam.op.idOk e.key.1 = true ∧ w.fam.op.idOk e.key.2 = true ∧ w.fam.op.idOk e.id = true ∧
    (b.nowMs != 0) = true ∧
    ∃ k, w.fam.case e.key = some k ∧
    ∃ c, w.fam.challenge w.ledger e.key e.id = some c ∧ Expire.Done K b a e k c w w' := by
  isi_ok [Expire.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    and_congr_right fun _ => exists_congr fun k => and_congr_right fun _ =>
    exists_congr fun c => and_congr_right fun _ => ?_
  unfold Expire.Done
  split <;> simp [eq_comm]

theorem Expire.within (K b a e) : (Expire.exec K b a e).Within Effects.transfers := by
  unfold Expire.exec; effects [Expire.first_within]

theorem Expire.conserves {K b a e w w'} (h : (Expire.exec K b a e).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Expire.within K b a e).supply_eq rfl rfl rfl h

/-- Deadline discipline: a pending challenge expires only after the resolution grace, and the full
bond goes back to its challenger. Anybody may trigger it. -/
theorem Expire.discipline {K b a e w w' k c} (h : (Expire.exec K b a e).run w = .ok ((), w'))
    (hk : w.fam.case e.key = some k) (hc : w.fam.challenge w.ledger e.key e.id = some c)
    (hd : c.decision = none) :
    k.spec.resolveBy < b.nowMs ∧ Settled K w.fam c k .expired w.ledger w'.ledger := by
  obtain ⟨_, _, _, _, k', hk', c', hc', hdone⟩ := (Expire.ok_iff ..).1 h
  rw [hk] at hk'; cases hk'
  rw [hc] at hc'; cases hc'
  simp only [Expire.Done, hd] at hdone
  obtain ⟨_, h1, _, n, _, m, _, l, hl, s, _, rfl⟩ := Expire.first_ok.1 hdone
  exact ⟨h1, hl⟩

end Iroha.Isi.SorafsMarket.Moderation
