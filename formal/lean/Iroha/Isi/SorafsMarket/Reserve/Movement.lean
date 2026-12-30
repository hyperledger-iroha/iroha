import Iroha.Isi.SorafsMarket.Reserve.Policy

/-! # SoraFS reserve: movement requests and decisions -/

namespace Iroha.Isi.SorafsMarket.Reserve

/-- `provider_for_policy`. -/
def project (p : PolicyRec) (s : State) (pid : Nat) : Option Account := do
  let a ← s.providers.get pid
  chk (a.valid pid)
  let g ← creditCap p.policy a.terms
  some { a with cap := if a.principal > g then a.principal else g, digest := p.digest }

def accrued (p : PolicyRec) (a : Account) (now : Nat) : Option Account := do
  let t ← p.policy.econ.tierCfg a.terms.tier
  a.accrue t.apr now

def State.movement (s : State) (id : Nat) : Option Movement := do
  let m ← s.movements.get id
  chk (m.valid id)
  some m

structure Request where
  id : Nat
  provider : Nat
  kind : MoveKind
  amount : Nat
  digest : Nat
  revision : Nat

def Request.record (b : Block) (a : AccountId) (r : Request) (d : Nat) : Movement :=
  ⟨r.id, r.provider, r.kind, r.amount, a, r.revision, d, .pending, b.now, none⟩

def Request.exec (b : Block) (a : AccountId) (r : Request) : Prog State Unit := do
  let w ← view
  let p ← expect (active b w.fam r.digest) .policy
  require (r.id != 0 && r.amount != 0) .malformed
  expectNone (w.fam.movements.get r.id) .alreadyExists
  let c ← expect (project p w.fam r.provider) .notFound
  require (c.terms.owner == a) .unauthorized
  require (c.revision == r.revision) .policy
  require (c.moves < p.policy.maxMoves) .policy
  let n ← expect (addMax u32Max c.moves 1) .arithmetic
  let c' ← expect ({ c with moves := n }.advance b.now) .policy
  let s ← expect (State.emit b { w.fam with
    providers := w.fam.providers.put r.provider c'
    movements := w.fam.movements.put r.id (r.record b a p.digest) }
    .requested r.provider (some r.id) p.digest c'.revision a) .policy
  setFam s

theorem Request.ok_iff (b a r w w') : (Request.exec b a r).run w = .ok ((), w') ↔
    ∃ p, active b w.fam r.digest = some p ∧ (r.id != 0) = true ∧ (r.amount != 0) = true ∧
    w.fam.movements.get r.id = none ∧
    ∃ c, project p w.fam r.provider = some c ∧ c.terms.owner = a ∧ c.revision = r.revision ∧
    c.moves < p.policy.maxMoves ∧
    ∃ n, addMax u32Max c.moves 1 = some n ∧
    ∃ c', { c with moves := n }.advance b.now = some c' ∧
    ∃ s, State.emit b { w.fam with
      providers := w.fam.providers.put r.provider c'
      movements := w.fam.movements.put r.id (r.record b a p.digest) }
      .requested r.provider (some r.id) p.digest c'.revision a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [Request.exec]

theorem Request.within (b a r) : (Request.exec b a r).Within Effects.tables := by
  unfold Request.exec; effects

theorem project_owner {p s pid c} (h : project p s pid = some c) :
    ∃ o, s.providers.get pid = some o ∧ o.valid pid = true ∧ c.terms = o.terms ∧
      c.revision = o.revision ∧ c.balance = o.balance ∧ c.principal = o.principal ∧
      c.moves = o.moves ∧ c.appeals = o.appeals ∧ c.accrued = o.accrued ∧
      c.rentAt = o.rentAt ∧ c.digest = p.digest := by
  simp only [project, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨o, ho, _, hv, g, _, rfl⟩ := h
  exact ⟨o, ho, hv, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Only the bound provider account requests a movement of its partition. -/
theorem Request.authority {b a r w w'} (h : (Request.exec b a r).run w = .ok ((), w')) :
    ∃ o, w.fam.providers.get r.provider = some o ∧ o.terms.owner = a := by
  obtain ⟨p, _, _, _, _, c, hc, ha, _⟩ := (Request.ok_iff ..).1 h
  obtain ⟨o, ho, _, ht, _⟩ := project_owner hc
  exact ⟨o, ho, ht ▸ ha⟩

/-- A movement identifier is used once. -/
theorem Request.once {b a r w w'} (h : (Request.exec b a r).run w = .ok ((), w')) :
    w.fam.movements.get r.id = none ∧
      w'.fam.movements.get r.id = some (r.record b a r.digest) := by
  obtain ⟨p, hp, _, _, hn, c, _, _, _, _, n, _, c', _, s, hs, rfl⟩ := (Request.ok_iff ..).1 h
  have hd : p.digest = r.digest := by
    simp only [active, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, beq_iff_eq,
      Option.some.injEq] at hp
    obtain ⟨_, _, _, _, q, _, _, he, _, _, rfl⟩ := hp
    exact he
  refine ⟨hn, ?_⟩
  show s.movements.get r.id = _
  rw [(emit_spec hs).1.rows.2.1, ← hd]
  exact Table.get_put_same _ _ _

/-! ## Decisions -/

/-- `credit_after_verified_reserve_withdrawal`: the credit row after the withdrawal, if any. -/
def State.creditAfter (s : State) (pid cur rem principal : Nat) : Option (Option Credit) :=
  match s.credit.get pid with
  | none => some none
  | some c => do
    let own ← xsub cur principal
    let bonded ← xor? c.bonded
    let slashed ← xor? c.slashed
    let committed ← xadd bonded slashed
    chk (committed ≤ own)
    let left ← xsub rem principal
    let next ← xsub left slashed
    chk (c.required ≤ next)
    chk (match s.stake.get pid with
      | none => true
      | some none => false
      | some (some d) => decide (d ≤ next))
    some (some { c with bonded := next })

/-- The provider account and credit row a decision leaves behind, before the revision bump. -/
def decided (p : PolicyRec) (s : State) (c : Account) (m : Movement) (approve : Bool) :
    Option (Account × Option Credit) :=
  if !approve then some (c, none) else
  match m.kind with
  | .topUp => (xadd c.balance m.amount).map (fun b => ({ c with balance := b }, none))
  | .withdrawal => do
    let d ← c.debt
    chk (d == 0)
    let rem ← xsub c.balance m.amount
    let q ← p.policy.econ.quote c.terms rem
    let ok ← q.meetsUnderwriting
    chk ok
    let cr ← s.creditAfter m.provider c.balance rem c.principal
    some ({ c with balance := rem }, cr)

/-- `validate_verified_reserve_withdrawal` against the still stored records. -/
def State.withdrawable (s : State) (p : PolicyRec) (m : Movement) (rev : Nat) : Bool :=
  match s.providers.get m.provider with
  | none => false
  | some o => o.valid m.provider && o.digest == p.digest && o.revision == rev &&
    m.digest == p.digest

structure Decide where
  id : Nat
  digest : Nat
  revision : Nat
  approve : Bool
  rationale : List UInt8

/-- The custody movement of an approved decision. -/
def Decide.pay (K : Kernel) (a : AccountId) (p : PolicyRec) (owner : AccountId) (m : Movement)
    (approve withdrawable : Bool) : Prog State Unit :=
  if !approve then pure () else
  match m.kind with
  | .topUp => Iroha.Isi.SorafsMarket.pay K (.user owner) (p.policy.ownerKey owner)
      p.policy.custodyKey m.amount
  | .withdrawal => do
    require withdrawable .policy
    Iroha.Isi.SorafsMarket.pay K (.reserve a) p.policy.custodyKey (p.policy.ownerKey owner) m.amount

def Decide.Moved (K : Kernel) (a : AccountId) (p : PolicyRec) (owner : AccountId) (m : Movement)
    (approve withdrawable : Bool) (l l' : Ledger) : Prop :=
  if !approve then l' = l else
  match m.kind with
  | .topUp => Paid K (.user owner) (p.policy.ownerKey owner) p.policy.custodyKey m.amount l l'
  | .withdrawal => withdrawable = true ∧
    Paid K (.reserve a) p.policy.custodyKey (p.policy.ownerKey owner) m.amount l l'

theorem Decide.pay_ok {K a p owner m ap wd} {w w' : World State} {u : Unit} :
    (Decide.pay K a p owner m ap wd).run w = .ok (u, w') ↔
      ∃ l, Decide.Moved K a p owner m ap wd w.ledger l ∧ w' = { w with ledger := l } := by
  unfold Decide.pay Decide.Moved
  cases ap
  · simp only [Bool.not_false, if_true, pure_ok_iff]
    exact ⟨fun h => ⟨_, rfl, h.2⟩, fun ⟨l, hl, h⟩ => ⟨trivial, by rw [h, hl]⟩⟩
  · cases m.kind
    · simpa using Iroha.Isi.SorafsMarket.pay_ok
    · simp only [Bool.not_true, Bool.false_eq_true, if_false, bind_ok_iff, require_ok_iff]
      constructor
      · rintro ⟨_, _, ⟨hw, rfl⟩, hp⟩
        obtain ⟨l, hl, rfl⟩ := Iroha.Isi.SorafsMarket.pay_ok.1 hp
        exact ⟨l, ⟨hw, hl⟩, rfl⟩
      · rintro ⟨l, ⟨hw, hl⟩, rfl⟩
        exact ⟨(), w, ⟨hw, rfl⟩, Iroha.Isi.SorafsMarket.pay_ok.2 ⟨l, hl, rfl⟩⟩

theorem Decide.pay_within {K a p owner m ap wd} :
    (Decide.pay K a p owner m ap wd).Within Effects.transfers := by
  unfold Decide.pay
  effects [Iroha.Isi.SorafsMarket.pay_within rfl]

def Decide.closed (b : Block) (a : AccountId) (d : Decide) (m : Movement) : Movement :=
  { m with status := if d.approve then .approved else .rejected
           decided := some (a, b.now, d.rationale) }

def Decide.writes (b : Block) (a : AccountId) (d : Decide) (s : State) (m : Movement)
    (c : Account) (cr : Option Credit) : State :=
  { s with
    providers := s.providers.put m.provider c
    movements := s.movements.put m.id (d.closed b a m)
    credit := match cr with | none => s.credit | some x => s.credit.put m.provider x }

end Iroha.Isi.SorafsMarket.Reserve
