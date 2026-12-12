import Iroha.Isi.SorafsMarket.Reserve.Movement

/-! # SoraFS reserve: rent charges and lifecycle aging -/

namespace Iroha.Isi.SorafsMarket.Reserve

/-- Optional payment: a zero amount moves nothing. -/
def payUnlessZero (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) : Prog State Unit :=
  if q == 0 then pure () else pay K p s t q

def PaidUnlessZero (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) (l l' : Ledger) : Prop :=
  if q = 0 then l' = l else Paid K p s t q l l'

theorem payUnlessZero_ok {K p s t q} {w w' : World State} {u : Unit} :
    (payUnlessZero K p s t q).run w = .ok (u, w') ↔
      ∃ l, PaidUnlessZero K p s t q w.ledger l ∧ w' = { w with ledger := l } := by
  unfold payUnlessZero PaidUnlessZero
  by_cases h : q = 0
  · simp only [h, beq_self_eq_true, if_true, pure_ok_iff]
    exact ⟨fun h => ⟨_, rfl, h.2⟩, fun ⟨l, hl, h⟩ => ⟨trivial, by rw [h, hl]⟩⟩
  · simpa [h] using pay_ok

theorem payUnlessZero_within {K p s t q} :
    (payUnlessZero K p s t q).Within Effects.transfers := by
  unfold payUnlessZero; effects [pay_within rfl]

structure Charge where
  provider : Nat
  digest : Nat
  revision : Nat
  periods : Nat

/-- The account after a rent charge, before the revision bump, and the rent due. -/
def Charge.bill (c : Charge) (p : PolicyRec) (a : Account) (now : Nat) : Option (Account × Nat) := do
  chk (a.updatedAt ≤ now)
  let due ← a.periodsDue now
  chk (c.periods ≤ due)
  let anchor ← addMax u64Max a.rentAt (month * c.periods)
  chk (anchor ≤ now)
  let a ← accrued p a now
  let q ← p.policy.econ.quote a.terms a.balance
  let rent ← xmul q.effectiveRent c.periods
  let alert ← q.needsTopUp
  some ({ a with days := 0, stage := if alert then .warning else .active, rentAt := anchor }, rent)

def Charge.exec (K : Kernel) (b : Block) (a : AccountId) (c : Charge) : Prog State Unit := do
  require (1 ≤ c.periods ∧ c.periods ≤ 12) .malformed
  let w ← view
  let p ← expect (active b w.fam c.digest) .policy
  require (a == p.policy.ops) .unauthorized
  let o ← expect (project p w.fam c.provider) .notFound
  require (o.revision == c.revision) .policy
  let r ← expect (c.bill p o b.now) .policy
  let n ← expect (r.1.advance b.now) .policy
  payUnlessZero K (.user n.terms.owner) (p.policy.ownerKey n.terms.owner) p.policy.treasuryKey r.2
  let s ← expect (State.emit b { w.fam with providers := w.fam.providers.put c.provider n }
    .rent c.provider none p.digest n.revision a) .policy
  setFam s

theorem Charge.ok_iff (K b a c w w') : (Charge.exec K b a c).run w = .ok ((), w') ↔
    (1 ≤ c.periods ∧ c.periods ≤ 12) ∧
    ∃ p, active b w.fam c.digest = some p ∧ a = p.policy.ops ∧
    ∃ o, project p w.fam c.provider = some o ∧ o.revision = c.revision ∧
    ∃ m rent, c.bill p o b.now = some (m, rent) ∧
    ∃ n, m.advance b.now = some n ∧
    ∃ l, PaidUnlessZero K (.user n.terms.owner) (p.policy.ownerKey n.terms.owner)
      p.policy.treasuryKey rent w.ledger l ∧
    ∃ s, State.emit b { w.fam with providers := w.fam.providers.put c.provider n }
      .rent c.provider none p.digest n.revision a = some s ∧ w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Charge.exec, payUnlessZero_ok, Prod.exists]
  constructor
  · rintro ⟨h1, h2, p, h3, h4, o, h5, h6, m, r, h7, n, h8, _, ⟨l, h9, rfl⟩, s, h10, rfl⟩
    exact ⟨h1, h2, p, h3, h4, o, h5, h6, m, r, h7, n, h8, l, h9, s, h10, rfl⟩
  · rintro ⟨h1, h2, p, h3, h4, o, h5, h6, m, r, h7, n, h8, l, h9, s, h10, rfl⟩
    exact ⟨h1, h2, p, h3, h4, o, h5, h6, m, r, h7, n, h8, _, ⟨l, h9, rfl⟩, s, h10, rfl⟩

theorem Charge.within (K b a c) : (Charge.exec K b a c).Within Effects.transfers := by
  unfold Charge.exec; effects [payUnlessZero_within]

theorem Charge.authority {K b a c w w'} (h : (Charge.exec K b a c).run w = .ok ((), w')) :
    ∃ p, active b w.fam c.digest = some p ∧ a = p.policy.ops := by
  obtain ⟨_, p, hp, ha, _⟩ := (Charge.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

theorem Charge.conserves {K b a c w w'} (h : (Charge.exec K b a c).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Charge.within K b a c).supply_eq rfl rfl rfl h

/-- Rent is charged only for whole elapsed periods, and the anchor advances by exactly the charged
periods: no period is charged twice and none is charged early. -/
theorem Charge.anchor {c : Charge} {p a now m r} (h : c.bill p a now = some (m, r)) :
    m.rentAt = a.rentAt + month * c.periods ∧ m.rentAt ≤ now ∧ m.balance = a.balance ∧
    m.principal = a.principal ∧ m.terms = a.terms ∧ m.revision = a.revision := by
  simp only [Charge.bill, accrued, Account.accrue, Option.bind_eq_bind, Option.bind_eq_some_iff,
    chk_some, addMax_some, Option.some.injEq, Prod.mk.injEq, decide_eq_true_eq] at h
  obtain ⟨_, _, due, _, _, _, _, ⟨_, rfl⟩, _, hn, a', ⟨t, _, e, _, hacc⟩, q, _, rent, _, al, _,
    rfl, rfl⟩ := h
  refine ⟨rfl, hn, ?_⟩
  split at hacc
  · cases hacc; exact ⟨rfl, rfl, rfl, rfl⟩
  · simp only [Option.bind_eq_some_iff] at hacc
    obtain ⟨_, _, x, _, hacc⟩ := hacc
    split at hacc
    · cases hacc; exact ⟨rfl, rfl, rfl, rfl⟩
    · simp only [Option.bind_eq_some_iff, Option.some.injEq] at hacc
      obtain ⟨_, _, _, _, rfl⟩ := hacc
      exact ⟨rfl, rfl, rfl, rfl⟩

/-! ## Lifecycle -/

structure Advance where
  provider : Nat
  digest : Nat
  revision : Nat
  days : Nat

/-- `provider_spendable_balance`. -/
def spendable (l : Ledger) (p : Policy) (o : AccountId) : Option Nat :=
  match l.bal (p.ownerKey o) with
  | none => some 0
  | some q => xor? q

/-- Aging is refused while one whole period is affordable. -/
def unaffordable (l : Ledger) (p : Policy) (o : AccountId) (due rent : Nat) : Bool :=
  if due == 0 then true else
  match spendable l p o with
  | none => false
  | some s => rent != 0 && decide (s < rent)

def Advance.next (c : Advance) (l : Ledger) (p : PolicyRec) (a : Account) (now : Nat) :
    Option Account := do
  chk (a.updatedAt ≤ now)
  let d ← a.daysDue now
  chk (c.days == d)
  let q ← p.policy.econ.quote a.terms a.balance
  let due ← a.periodsDue now
  chk (unaffordable l p.policy a.terms.owner due q.effectiveRent)
  let st ← q.stage c.days p.policy.grace p.policy.dflt
  chk (a.stage != st || a.days != d)
  let a ← accrued p a now
  some { a with stage := st, days := d }

def Advance.exec (b : Block) (a : AccountId) (c : Advance) : Prog State Unit := do
  let w ← view
  let p ← expect (active b w.fam c.digest) .policy
  require (a == p.policy.ops) .unauthorized
  let o ← expect (project p w.fam c.provider) .notFound
  require (o.revision == c.revision) .policy
  let m ← expect (c.next w.ledger p o b.now) .policy
  let n ← expect (m.advance b.now) .policy
  let s ← expect (State.emit b { w.fam with providers := w.fam.providers.put c.provider n }
    .lifecycle c.provider none p.digest n.revision a) .policy
  setFam s

theorem Advance.ok_iff (b a c w w') : (Advance.exec b a c).run w = .ok ((), w') ↔
    ∃ p, active b w.fam c.digest = some p ∧ a = p.policy.ops ∧
    ∃ o, project p w.fam c.provider = some o ∧ o.revision = c.revision ∧
    ∃ m, c.next w.ledger p o b.now = some m ∧
    ∃ n, m.advance b.now = some n ∧
    ∃ s, State.emit b { w.fam with providers := w.fam.providers.put c.provider n }
      .lifecycle c.provider none p.digest n.revision a = some s ∧ w' = { w with fam := s } := by
  isi_ok [Advance.exec]

theorem Advance.within (b a c) : (Advance.exec b a c).Within Effects.tables := by
  unfold Advance.exec; effects

theorem Advance.authority {b a c w w'} (h : (Advance.exec b a c).run w = .ok ((), w')) :
    ∃ p, active b w.fam c.digest = some p ∧ a = p.policy.ops := by
  obtain ⟨p, hp, ha, _⟩ := (Advance.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

end Iroha.Isi.SorafsMarket.Reserve
