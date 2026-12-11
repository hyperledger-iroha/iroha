import Iroha.Isi.SorafsMarket.Reserve.Movement

/-! # SoraFS reserve: credit draws and repayments -/

namespace Iroha.Isi.SorafsMarket.Reserve

structure Draw where
  provider : Nat
  digest : Nat
  revision : Nat
  amount : Nat

/-- The account after a draw, before the revision bump. -/
def Draw.next (d : Draw) (p : PolicyRec) (a : Account) (now : Nat) : Option Account := do
  let a ← accrued p a now
  let free ← capped a.cap a.principal
  chk (d.amount ≤ free)
  let pr ← xadd a.principal d.amount
  let bal ← xadd a.balance d.amount
  some { a with principal := pr, balance := bal }

def Draw.exec (K : Kernel) (b : Block) (a : AccountId) (d : Draw) : Prog State Unit := do
  require (d.amount != 0) .malformed
  let w ← view
  let p ← expect (active b w.fam d.digest) .policy
  require (a == p.policy.ops) .unauthorized
  let o ← expect (project p w.fam d.provider) .notFound
  require (o.revision == d.revision) .policy
  let m ← expect (d.next p o b.now) .policy
  let n ← expect (m.advance b.now) .policy
  pay K (.user p.policy.treasury) p.policy.treasuryKey p.policy.custodyKey d.amount
  let s ← expect (State.emit b { w.fam with providers := w.fam.providers.put d.provider n }
    .drawn d.provider none p.digest n.revision a) .policy
  setFam s

theorem Draw.ok_iff (K b a d w w') : (Draw.exec K b a d).run w = .ok ((), w') ↔
    (d.amount != 0) = true ∧
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.ops ∧
    ∃ o, project p w.fam d.provider = some o ∧ o.revision = d.revision ∧
    ∃ m, d.next p o b.now = some m ∧
    ∃ n, m.advance b.now = some n ∧
    ∃ l, Paid K (.user p.policy.treasury) p.policy.treasuryKey p.policy.custodyKey d.amount
      w.ledger l ∧
    ∃ s, State.emit b { w.fam with providers := w.fam.providers.put d.provider n }
      .drawn d.provider none p.digest n.revision a = some s ∧ w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Draw.exec, pay_ok]
  constructor
  · rintro ⟨h1, p, h2, h3, o, h4, h5, m, h6, n, h7, _, ⟨l, h8, rfl⟩, s, h9, rfl⟩
    exact ⟨h1, p, h2, h3, o, h4, h5, m, h6, n, h7, l, h8, s, h9, rfl⟩
  · rintro ⟨h1, p, h2, h3, o, h4, h5, m, h6, n, h7, l, h8, s, h9, rfl⟩
    exact ⟨h1, p, h2, h3, o, h4, h5, m, h6, n, h7, _, ⟨l, h8, rfl⟩, s, h9, rfl⟩

theorem Draw.within (K b a d) : (Draw.exec K b a d).Within Effects.transfers := by
  unfold Draw.exec; effects [pay_within rfl]

theorem Draw.authority {K b a d w w'} (h : (Draw.exec K b a d).run w = .ok ((), w')) :
    ∃ p, active b w.fam d.digest = some p ∧ a = p.policy.ops := by
  obtain ⟨_, p, hp, ha, _⟩ := (Draw.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

theorem Draw.conserves {K b a d w w'} (h : (Draw.exec K b a d).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Draw.within K b a d).supply_eq rfl rfl rfl h

/-- Accrual changes only interest and its anchor. -/
theorem accrued_spec {p a now c} (h : accrued p a now = some c) :
    c.principal = a.principal ∧ c.balance = a.balance ∧ c.cap = a.cap ∧ c.terms = a.terms ∧
    c.revision = a.revision ∧ c.moves = a.moves ∧ c.appeals = a.appeals ∧ c.digest = a.digest ∧
    a.accrued ≤ c.accrued := by
  simp only [accrued, Account.accrue, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨t, _, e, _, hacc⟩ := h
  split at hacc
  · cases hacc; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  · simp only [Option.bind_eq_some_iff] at hacc
    obtain ⟨_, _, x, _, hacc⟩ := hacc
    split at hacc
    · cases hacc; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _⟩
    · simp only [Option.bind_eq_some_iff, Option.some.injEq, xadd_some] at hacc
      obtain ⟨_, _, _, ⟨_, _, rfl⟩, rfl⟩ := hacc
      exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_add_right _ _⟩

theorem capped_le {a b c : Nat} (h : capped a b = some c) (hb : b ≤ a) : b + c = a := by
  unfold capped at h
  rw [if_neg (Nat.not_lt.2 hb), xsub_some] at h
  omega

/-- A draw raises principal and partition by the same amount and never exceeds the credit cap. -/
theorem Draw.bounded {d : Draw} {p a now m} (hv : a.principal ≤ a.cap)
    (h : d.next p a now = some m) :
    m.principal = a.principal + d.amount ∧ m.balance = a.balance + d.amount ∧
    m.principal ≤ m.cap := by
  simp only [Draw.next, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, xadd_some,
    Option.some.injEq, decide_eq_true_eq] at h
  obtain ⟨c, hc, f, hf, _, hle, _, ⟨_, _, rfl⟩, _, ⟨_, _, rfl⟩, rfl⟩ := h
  obtain ⟨h1, h2, h3, _⟩ := accrued_spec hc
  have := capped_le hf (by rw [h1, h3]; exact hv)
  refine ⟨by simp [h1], by simp [h2], ?_⟩
  show c.principal + d.amount ≤ c.cap
  omega

/-! ## Repayment -/

structure Repay where
  provider : Nat
  digest : Nat
  revision : Nat
  amount : Nat

/-- The account after a repayment, before the revision bump: interest first, then principal. -/
def Repay.next (r : Repay) (p : PolicyRec) (a : Account) (now : Nat) : Option Account := do
  let a ← accrued p a now
  let debt ← a.debt
  chk (r.amount ≤ debt)
  let left ← xsub a.accrued (min r.amount a.accrued)
  let pr ← xsub r.amount (min r.amount a.accrued)
  let principal ← xsub a.principal pr
  let g ← creditCap p.policy a.terms
  some { a with accrued := left, principal := principal,
                cap := if principal > g then principal else g }

def Repay.exec (K : Kernel) (b : Block) (a : AccountId) (r : Repay) : Prog State Unit := do
  require (r.amount != 0) .malformed
  let w ← view
  let p ← expect (active b w.fam r.digest) .policy
  let o ← expect (project p w.fam r.provider) .notFound
  require (o.terms.owner == a) .unauthorized
  require (o.revision == r.revision) .policy
  let m ← expect (r.next p o b.now) .policy
  let n ← expect (m.advance b.now) .policy
  pay K (.user n.terms.owner) (p.policy.ownerKey n.terms.owner) p.policy.treasuryKey r.amount
  let s ← expect (State.emit b { w.fam with providers := w.fam.providers.put r.provider n }
    .repaid r.provider none p.digest n.revision a) .policy
  setFam s

theorem Repay.ok_iff (K b a r w w') : (Repay.exec K b a r).run w = .ok ((), w') ↔
    (r.amount != 0) = true ∧
    ∃ p, active b w.fam r.digest = some p ∧
    ∃ o, project p w.fam r.provider = some o ∧ o.terms.owner = a ∧ o.revision = r.revision ∧
    ∃ m, r.next p o b.now = some m ∧
    ∃ n, m.advance b.now = some n ∧
    ∃ l, Paid K (.user n.terms.owner) (p.policy.ownerKey n.terms.owner) p.policy.treasuryKey
      r.amount w.ledger l ∧
    ∃ s, State.emit b { w.fam with providers := w.fam.providers.put r.provider n }
      .repaid r.provider none p.digest n.revision a = some s ∧ w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Repay.exec, pay_ok]
  constructor
  · rintro ⟨h1, p, h2, o, h3, h4, h5, m, h6, n, h7, _, ⟨l, h8, rfl⟩, s, h9, rfl⟩
    exact ⟨h1, p, h2, o, h3, h4, h5, m, h6, n, h7, l, h8, s, h9, rfl⟩
  · rintro ⟨h1, p, h2, o, h3, h4, h5, m, h6, n, h7, l, h8, s, h9, rfl⟩
    exact ⟨h1, p, h2, o, h3, h4, h5, m, h6, n, h7, _, ⟨l, h8, rfl⟩, s, h9, rfl⟩

theorem Repay.within (K b a r) : (Repay.exec K b a r).Within Effects.transfers := by
  unfold Repay.exec; effects [pay_within rfl]

theorem Repay.authority {K b a r w w'} (h : (Repay.exec K b a r).run w = .ok ((), w')) :
    ∃ o, w.fam.providers.get r.provider = some o ∧ o.terms.owner = a := by
  obtain ⟨_, p, _, c, hc, ha, _⟩ := (Repay.ok_iff ..).1 h
  obtain ⟨o, ho, _, ht, _⟩ := project_owner hc
  exact ⟨o, ho, ht ▸ ha⟩

theorem Repay.conserves {K b a r w w'} (h : (Repay.exec K b a r).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Repay.within K b a r).supply_eq rfl rfl rfl h

/-- A repayment reduces principal plus accrued interest by exactly the repaid amount, and never
touches the provider partition. -/
theorem Repay.exact {r : Repay} {p a now m} (h : r.next p a now = some m) :
    ∃ c, accrued p a now = some c ∧
      m.principal + m.accrued + r.amount = c.principal + c.accrued ∧ m.balance = a.balance ∧
      m.principal ≤ a.principal ∧ m.principal ≤ m.cap := by
  simp only [Repay.next, Account.debt, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    xadd_some, xsub_some, Option.some.injEq, decide_eq_true_eq] at h
  obtain ⟨c, hc, _, ⟨_, _, rfl⟩, _, hle, _, ⟨hb, _, _, rfl⟩, _, ⟨hb2, _, _, rfl⟩, _,
    ⟨hb3, _, _, rfl⟩, g, _, rfl⟩ := h
  obtain ⟨h1, h2, _⟩ := accrued_spec hc
  refine ⟨c, hc, ?_, h2, ?_, ?_⟩
  · show c.principal - (r.amount - min r.amount c.accrued) +
      (c.accrued - min r.amount c.accrued) + r.amount = _
    omega
  · show c.principal - _ ≤ _
    omega
  · show c.principal - _ ≤ ite _ _ _
    split <;> omega

end Iroha.Isi.SorafsMarket.Reserve
