import Iroha.Isi.SorafsMarket.Reserve.Movement

/-! # SoraFS reserve: the movement decision -/

namespace Iroha.Isi.SorafsMarket.Reserve

def Decide.exec (K : Kernel) (b : Block) (a : AccountId) (d : Decide) : Prog State Unit := do
  require (reasonOk d.rationale) .malformed
  let w ← view
  let p ← expect (active b w.fam d.digest) .policy
  require (a == p.policy.decider) .unauthorized
  let m ← expect (w.fam.movement d.id) .notFound
  require (m.status == .pending) .policy
  let c ← expect (project p w.fam m.provider) .notFound
  require (c.revision == d.revision) .policy
  let c ← expect (accrued p c b.now) .arithmetic
  let n ← expect (subNat c.moves 1) .arithmetic
  let r ← expect (decided p w.fam { c with moves := n } m d.approve) .policy
  let c' ← expect (r.1.advance b.now) .policy
  Decide.pay K a p c'.terms.owner m d.approve (w.fam.withdrawable p m d.revision)
  let s ← expect (State.emit b (d.writes b a w.fam m c' r.2)
    (if d.approve then .approved else .rejected) m.provider (some m.id) p.digest c'.revision a)
    .policy
  setFam s

theorem Decide.ok_iff (K b a d w w') : (Decide.exec K b a d).run w = .ok ((), w') ↔
    reasonOk d.rationale = true ∧
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.decider ∧
    ∃ m, w.fam.movement d.id = some m ∧ m.status = .pending ∧
    ∃ c, project p w.fam m.provider = some c ∧ c.revision = d.revision ∧
    ∃ c1, accrued p c b.now = some c1 ∧
    ∃ n, subNat c1.moves 1 = some n ∧
    ∃ c2 cr, decided p w.fam { c1 with moves := n } m d.approve = some (c2, cr) ∧
    ∃ c', c2.advance b.now = some c' ∧
    ∃ l, Decide.Moved K a p c'.terms.owner m d.approve (w.fam.withdrawable p m d.revision)
      w.ledger l ∧
    ∃ s, State.emit b (d.writes b a w.fam m c' cr)
      (if d.approve then .approved else .rejected) m.provider (some m.id) p.digest c'.revision a
      = some s ∧ w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Decide.exec, Decide.pay_ok, Prod.exists]
  constructor
  · rintro ⟨h1, p, h2, h3, m, h4, h5, c, h6, h7, c1, h8, n, h9, c2, cr, h10, c', h11, _,
      ⟨l, h12, rfl⟩, s, h13, rfl⟩
    exact ⟨h1, p, h2, h3, m, h4, h5, c, h6, h7, c1, h8, n, h9, c2, cr, h10, c', h11, l, h12, s,
      h13, rfl⟩
  · rintro ⟨h1, p, h2, h3, m, h4, h5, c, h6, h7, c1, h8, n, h9, c2, cr, h10, c', h11, l, h12, s,
      h13, rfl⟩
    exact ⟨h1, p, h2, h3, m, h4, h5, c, h6, h7, c1, h8, n, h9, c2, cr, h10, c', h11, _,
      ⟨l, h12, rfl⟩, s, h13, rfl⟩

theorem Decide.within (K b a d) : (Decide.exec K b a d).Within Effects.transfers := by
  unfold Decide.exec
  effects [Decide.pay_within]

/-- Only the exact governed decision account decides. -/
theorem Decide.authority {K b a d w w'} (h : (Decide.exec K b a d).run w = .ok ((), w')) :
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.decider := by
  obtain ⟨_, p, hp, ha, _⟩ := (Decide.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

/-- A decision changes no definition total: it only moves value. -/
theorem Decide.conserves {K b a d w w'} (h : (Decide.exec K b a d).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply :=
  (Decide.within K b a d).supply_eq rfl rfl rfl h

/-- A decided movement is terminal: it cannot be decided again, so custody moves at most once. -/
theorem Decide.once {K b a d w w'} (h : (Decide.exec K b a d).run w = .ok ((), w'))
    (K' : Kernel) (b' : Block) (a' : AccountId) (d' : Decide) (hd : d'.id = d.id)
    (w'' : World State) : (Decide.exec K' b' a' d').run w' ≠ .ok ((), w'') := by
  obtain ⟨_, p, _, _, m, hm, _, c, _, _, c1, _, n, _, c2, cr, _, c', _, l, _, s, hs, rfl⟩ :=
    (Decide.ok_iff ..).1 h
  intro h'
  obtain ⟨_, q, _, _, m', hm', hp, _⟩ := (Decide.ok_iff ..).1 h'
  have hid : m.id = d.id := by
    simp only [State.movement, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at hm
    obtain ⟨m0, _, _, hv, rfl⟩ := hm
    simp only [Movement.valid, Bool.and_eq_true, beq_iff_eq] at hv
    exact hv.1.1.1.1.1.1
  have hg : s.movements.get d.id = some (d.closed b a m) := by
    rw [(emit_spec hs).1.rows.2.1]
    simp [Decide.writes, hid]
  simp only [State.movement, hd, hg, Option.bind_eq_bind, Option.bind_some,
    Option.bind_eq_some_iff, chk_some, Option.some.injEq] at hm'
  obtain ⟨_, _, rfl⟩ := hm'
  simp only [Decide.closed] at hp
  by_cases hh : d.approve = true <;> simp [hh] at hp

end Iroha.Isi.SorafsMarket.Reserve
