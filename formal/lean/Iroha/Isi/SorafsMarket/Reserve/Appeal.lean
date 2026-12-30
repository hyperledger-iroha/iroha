import Iroha.Isi.SorafsMarket.Reserve.Movement

/-! # SoraFS reserve: lifecycle appeals -/

namespace Iroha.Isi.SorafsMarket.Reserve

structure Submit where
  id : Nat
  provider : Nat
  digest : Nat
  revision : Nat
  stage : Stage
  reason : List UInt8
  evidence : Option Nat

def Submit.record (b : Block) (a : AccountId) (r : Submit) : Appeal :=
  ⟨r.id, r.provider, a, r.stage, r.reason, r.evidence, r.revision, .pending, b.now, none⟩

def Submit.exec (b : Block) (a : AccountId) (r : Submit) : Prog State Unit := do
  let w ← view
  let p ← expect (active b w.fam r.digest) .policy
  require (r.id != 0 && reasonOk r.reason && r.evidence != some 0) .malformed
  expectNone (w.fam.appeals.get r.id) .alreadyExists
  let c ← expect (project p w.fam r.provider) .notFound
  require (c.terms.owner == a) .unauthorized
  require (c.revision == r.revision) .policy
  require (c.appeals < p.policy.maxAppeals) .policy
  let n ← expect (addMax u32Max c.appeals 1) .arithmetic
  let c' ← expect ({ c with appeals := n }.advance b.now) .policy
  let s ← expect (State.emit b { w.fam with
    providers := w.fam.providers.put r.provider c'
    appeals := w.fam.appeals.put r.id (r.record b a) }
    .appealed r.provider (some r.id) p.digest c'.revision a) .policy
  setFam s

theorem Submit.ok_iff (b a r w w') : (Submit.exec b a r).run w = .ok ((), w') ↔
    ∃ p, active b w.fam r.digest = some p ∧ (r.id != 0) = true ∧ reasonOk r.reason = true ∧
    (r.evidence != some 0) = true ∧ w.fam.appeals.get r.id = none ∧
    ∃ c, project p w.fam r.provider = some c ∧ c.terms.owner = a ∧ c.revision = r.revision ∧
    c.appeals < p.policy.maxAppeals ∧
    ∃ n, addMax u32Max c.appeals 1 = some n ∧
    ∃ c', { c with appeals := n }.advance b.now = some c' ∧
    ∃ s, State.emit b { w.fam with
      providers := w.fam.providers.put r.provider c'
      appeals := w.fam.appeals.put r.id (r.record b a) }
      .appealed r.provider (some r.id) p.digest c'.revision a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [Submit.exec]

theorem Submit.within (b a r) : (Submit.exec b a r).Within Effects.tables := by
  unfold Submit.exec; effects

theorem Submit.authority {b a r w w'} (h : (Submit.exec b a r).run w = .ok ((), w')) :
    ∃ o, w.fam.providers.get r.provider = some o ∧ o.terms.owner = a := by
  obtain ⟨p, _, _, _, _, _, c, hc, ha, _⟩ := (Submit.ok_iff ..).1 h
  obtain ⟨o, ho, _, ht, _⟩ := project_owner hc
  exact ⟨o, ho, ht ▸ ha⟩

theorem Submit.once {b a r w w'} (h : (Submit.exec b a r).run w = .ok ((), w')) :
    w.fam.appeals.get r.id = none ∧ w'.fam.appeals.get r.id = some (r.record b a) := by
  obtain ⟨p, _, _, _, _, hn, c, _, _, _, _, n, _, c', _, s, hs, rfl⟩ := (Submit.ok_iff ..).1 h
  refine ⟨hn, ?_⟩
  show s.appeals.get r.id = _
  rw [(emit_spec hs).1.rows.2.2.1]
  exact Table.get_put_same _ _ _

/-! ## Decision -/

structure Judge where
  id : Nat
  digest : Nat
  revision : Nat
  accept : Bool
  rationale : List UInt8

def State.appeal (s : State) (id : Nat) : Option Appeal := do
  let m ← s.appeals.get id
  chk (m.valid id)
  some m

def Judge.closed (b : Block) (a : AccountId) (d : Judge) (m : Appeal) : Appeal :=
  { m with status := if d.accept then .approved else .rejected
           decided := some (a, b.now, d.rationale) }

def Judge.account (d : Judge) (m : Appeal) (n : Nat) (c : Account) : Account :=
  { c with appeals := n, stage := if d.accept then m.stage else c.stage }

def Judge.exec (b : Block) (a : AccountId) (d : Judge) : Prog State Unit := do
  require (reasonOk d.rationale) .malformed
  let w ← view
  let p ← expect (active b w.fam d.digest) .policy
  require (a == p.policy.decider) .unauthorized
  let m ← expect (w.fam.appeal d.id) .notFound
  require (m.status == .pending) .policy
  let c ← expect (project p w.fam m.provider) .notFound
  require (c.revision == d.revision) .policy
  let n ← expect (subNat c.appeals 1) .arithmetic
  let c' ← expect ((d.account m n c).advance b.now) .policy
  let s ← expect (State.emit b { w.fam with
    providers := w.fam.providers.put m.provider c'
    appeals := w.fam.appeals.put m.id (d.closed b a m) }
    (if d.accept then .accepted else .refused) m.provider (some m.id) p.digest c'.revision a)
    .policy
  setFam s

theorem Judge.ok_iff (b a d w w') : (Judge.exec b a d).run w = .ok ((), w') ↔
    reasonOk d.rationale = true ∧
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.decider ∧
    ∃ m, w.fam.appeal d.id = some m ∧ m.status = .pending ∧
    ∃ c, project p w.fam m.provider = some c ∧ c.revision = d.revision ∧
    ∃ n, subNat c.appeals 1 = some n ∧
    ∃ c', (d.account m n c).advance b.now = some c' ∧
    ∃ s, State.emit b { w.fam with
      providers := w.fam.providers.put m.provider c'
      appeals := w.fam.appeals.put m.id (d.closed b a m) }
      (if d.accept then .accepted else .refused) m.provider (some m.id) p.digest c'.revision a
      = some s ∧ w' = { w with fam := s } := by
  isi_ok [Judge.exec]

theorem Judge.within (b a d) : (Judge.exec b a d).Within Effects.tables := by
  unfold Judge.exec; effects

theorem Judge.authority {b a d w w'} (h : (Judge.exec b a d).run w = .ok ((), w')) :
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.decider := by
  obtain ⟨_, p, hp, ha, _⟩ := (Judge.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

/-- A decided appeal is terminal. -/
theorem Judge.once {b a d w w'} (h : (Judge.exec b a d).run w = .ok ((), w'))
    (b' : Block) (a' : AccountId) (d' : Judge) (hd : d'.id = d.id) (w'' : World State) :
    (Judge.exec b' a' d').run w' ≠ .ok ((), w'') := by
  obtain ⟨_, p, _, _, m, hm, _, c, _, _, n, _, c', _, s, hs, rfl⟩ := (Judge.ok_iff ..).1 h
  intro h'
  obtain ⟨_, q, _, _, m', hm', hp, _⟩ := (Judge.ok_iff ..).1 h'
  have hid : m.id = d.id := by
    simp only [State.appeal, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at hm
    obtain ⟨m0, _, _, hv, rfl⟩ := hm
    simp only [Appeal.valid, Bool.and_eq_true, beq_iff_eq] at hv
    exact hv.1.1.1.1.1.1
  have hg : s.appeals.get d.id = some (d.closed b a m) := by
    rw [(emit_spec hs).1.rows.2.2.1]
    simp [hid]
  simp only [State.appeal, hd, hg, Option.bind_eq_bind, Option.bind_some,
    Option.bind_eq_some_iff, chk_some, Option.some.injEq] at hm'
  obtain ⟨_, _, rfl⟩ := hm'
  simp only [Judge.closed] at hp
  by_cases hh : d.accept = true <;> simp [hh] at hp

end Iroha.Isi.SorafsMarket.Reserve
