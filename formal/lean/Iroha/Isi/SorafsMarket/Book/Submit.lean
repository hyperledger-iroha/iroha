import Iroha.Isi.SorafsMarket.Book.Journal

/-! # SoraFS orderbook: policy activation and order admission -/

namespace Iroha.Isi.SorafsMarket.Book

def prices : Perm := unit "CanSetSorafsPricing"

def event (k : EKind) (rev : Nat) (a : AccountId) : Event :=
  ⟨0, 0, 0, k, none, none, none, none, none, rev, a, 0⟩

/-- Status after a policy activation, or a refusal. -/
def State.activates (b : Block) (s : State) (p : Policy) : Option Status :=
  match s.policy with
  | none => do
    chk (p.revision == 1 && p.predecessor.isNone)
    chk s.status.isNone
    some { updated := b.now }
  | some cur => do
    let c ← s.live b.now
    chk (cur.policy.revision + 1 ≤ u64Max && p.revision == cur.policy.revision + 1)
    chk (p.predecessor == some cur.digest && p.market == cur.policy.market)
    some c

def SetPolicy.state (b : Block) (a : AccountId) (p : Policy) (s : State) (c : Status) : State :=
  { s with policy := some ⟨p, s.op.policy p, b.now, a⟩, status := some c }

def SetPolicy.exec (b : Block) (a : AccountId) (p : Policy) : Prog State Unit := do
  requirePerm a prices
  require p.valid .malformed
  require (b.now != 0) .policy
  let w ← view
  require w.fam.policyReadable .malformed
  let c ← expect (w.fam.activates b p) .policy
  let s ← expect ((SetPolicy.state b a p w.fam c).emit b (event .policy c.revision a)) .policy
  setFam s

theorem SetPolicy.ok_iff (b a p w w') : (SetPolicy.exec b a p).run w = .ok ((), w') ↔
    w.authz.holds a prices = true ∧ p.valid = true ∧ (b.now != 0) = true ∧
    w.fam.policyReadable = true ∧
    ∃ c, w.fam.activates b p = some c ∧
    ∃ s, (SetPolicy.state b a p w.fam c).emit b (event .policy c.revision a) = some s ∧
    w' = { w with fam := s } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.within (b a p) : (SetPolicy.exec b a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    w.authz.holds a prices = true := ((SetPolicy.ok_iff ..).1 h).1

/-- Revisions strictly increase and the market identity is immutable. -/
theorem SetPolicy.revision {b a p w w' cur} (hc : w.fam.policy = some cur)
    (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    p.revision = cur.policy.revision + 1 ∧ p.predecessor = some cur.digest ∧
    p.market = cur.policy.market := by
  obtain ⟨_, _, _, _, c, ha, _⟩ := (SetPolicy.ok_iff ..).1 h
  simp only [State.activates, hc, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Bool.and_eq_true, beq_iff_eq] at ha
  obtain ⟨_, _, _, ⟨_, h1⟩, _, ⟨h2, h3⟩, _⟩ := ha
  exact ⟨h1, h2, h3⟩

/-! ## Admission -/

/-- `validate_order_policy`. -/
def admitted (o : Order) (p : Policy) (now : Nat) : Bool :=
  !p.paused && o.remaining == o.qty && decide (p.minGib ≤ o.qty ∧ o.qty ≤ p.maxGib) &&
  o.price % (p.tickMicro * 10 ^ 22) == 0 && decide (o.makerFee ≤ p.maxMaker) &&
  decide (o.takerFee ≤ p.maxTaker) && decide (now < o.expiry) &&
  decide (o.expiry - now ≤ p.maxLifetime)

/-- `provider_binding_is_current` and `provider_advert_is_eligible`. -/
def State.bindingOk (s : State) (pid : Nat) (owner : AccountId) : Bool :=
  s.owners.get pid == some owner

def State.eligible (s : State) (pid : Nat) (owner : AccountId) : Bool :=
  s.bindingOk pid owner && (s.reserve.get pid).any (fun r => r.1 == owner && !r.2)

/-- Provider conditions of an ask. -/
def State.askOk (s : State) (o : Order) : Bool :=
  match o.provider with
  | none => true
  | some pid => s.eligible pid o.owner

/-- `bid_order_escrow_requirement_v1`. -/
def bidLock (o : Order) (maxMaker maxTaker : Nat) : Option Nat := do
  let g ← xmul o.price o.qty
  let f ← xratio g (max (o.makerFee + maxTaker) (o.takerFee + maxMaker)) 10000
  xadd g f

/-- The custody binding of a new order. -/
def State.newBinding (s : State) (o : Order) (p : Policy) : Option (Option Binding) :=
  match o.side with
  | .ask => some none
  | .bid => do
    chk (!s.orderMarks.contains (s.op.orderEscrow o.id))
    let q ← bidLock o p.maxMaker p.maxTaker
    some (some ⟨s.op.orderEscrow o.id, s.feeAsset, q⟩)

/-- Counters after an admission. -/
def Status.admit (c : Status) (now : Nat) : Option Status := do
  chk (c.open_ + c.partial_ < 4096)
  let n ← addMax u64Max c.nextOrder 1
  let r ← addMax u64Max c.revision 1
  let o ← addMax u64Max c.open_ 1
  some { c with nextOrder := n, revision := r, open_ := o, updated := now }

def newRec (o : Order) (p : PolicyRec) (now seq : Nat) (bd : Option Binding) : Rec :=
  ⟨o, p.digest, now, seq, o.remaining, bd, o.provider, .open_, now, none⟩

/-- Value effects of the orderbook: movements and custody account creation. -/
def market : Effects := { fam := true, moves := true, registers := true }

/-- `ensure_custody_account`. -/
def ensureAccount (a : AccountId) : Prog State Unit := do
  let w ← view
  if w.ledger.account a then pure () else ledger (.account a true)

def newLock (b : Binding) (owner custody : AccountId) (expMs : Nat) : Lock :=
  ⟨b.escrow, owner, some owner, b.asset, b.locked, custody, .locked, b.locked, some owner,
    some expMs, none⟩

/-- `open_orderbook_order_asset_lock`. -/
def openLock (K : Kernel) (b : Binding) (owner : AccountId) (expMs : Nat) : Prog State Unit := do
  let w ← view
  require (!w.fam.orderMarks.contains b.escrow && !w.fam.channelMarks.contains b.escrow) .policy
  expectNone (w.fam.locks.get b.escrow) .alreadyExists
  require (b.locked != 0) .spec
  let sp ← expect (w.ledger.spec b.asset) .notFound
  require (sp.admits b.locked) .spec
  require (w.ledger.account owner) .notFound
  ensureAccount (w.fam.op.custody b.escrow b.asset)
  pay K (.escrow b.escrow) (holding b.asset owner)
    (holding b.asset (w.fam.op.custody b.escrow b.asset)) b.locked
  modifyFam (fun s => { s with
    locks := s.locks.put b.escrow (newLock b owner (s.op.custody b.escrow b.asset) expMs)
    orderMarks := b.escrow :: s.orderMarks })

def openIf (K : Kernel) (b : Option Binding) (o : Order) : Prog State Unit :=
  match b with
  | none => pure ()
  | some b => openLock K b o.owner (o.expiry * 1000)

theorem openIf_within {K b o} : (openIf K b o).Within market := by
  unfold openIf openLock ensureAccount
  effects [pay_within rfl]

def Submit.state (s : State) (o : Order) (r : Rec) (c : Status) : State :=
  { s with
    nonces := s.nonces.put o.owner o.nonce
    orders := s.orders.put o.id r
    status := some c }

/-- The owner's nonce strictly advances. -/
def State.nonceOk (s : State) (a : AccountId) (n : Nat) : Bool :=
  match s.nonces.get a with
  | none => true
  | some m => m != 0 && decide (m < n)

structure Submit where
  order : Order
  digest : Nat

def Submit.exec (K : Kernel) (b : Block) (a : AccountId) (x : Submit) : Prog State Unit := do
  let w ← view
  require (x.order.valid w.fam.op && w.fam.op.signed x.order) .verification
  let p ← expect (active b w.fam x.digest) .policy
  require (admitted x.order p.policy b.now) .policy
  require (x.order.owner == a) .unauthorized
  require (w.fam.askOk x.order) .policy
  let bd ← expect (w.fam.newBinding x.order p.policy) .policy
  expectNone (w.fam.orders.get x.order.id) .alreadyExists
  require (w.fam.nonceOk a x.order.nonce) .policy
  let c ← expect (w.fam.live b.now) .policy
  let c' ← expect (c.admit b.now) .policy
  require (x.order.expiry * 1000 ≤ u64Max) .arithmetic
  openIf K bd x.order
  let m ← view
  let s ← expect ((Submit.state m.fam x.order (newRec x.order p b.now c.nextOrder bd) c').emit b
    { event .admitted c'.revision a with order := some x.order.id, provider := x.order.provider })
    .policy
  setFam s

theorem Submit.ok_iff (K b a x w w') : (Submit.exec K b a x).run w = .ok ((), w') ↔
    x.order.valid w.fam.op = true ∧ w.fam.op.signed x.order = true ∧
    ∃ p, active b w.fam x.digest = some p ∧ admitted x.order p.policy b.now = true ∧
    x.order.owner = a ∧ w.fam.askOk x.order = true ∧
    ∃ bd, w.fam.newBinding x.order p.policy = some bd ∧ w.fam.orders.get x.order.id = none ∧
    w.fam.nonceOk a x.order.nonce = true ∧
    ∃ c, w.fam.live b.now = some c ∧ ∃ c', c.admit b.now = some c' ∧
    x.order.expiry * 1000 ≤ u64Max ∧
    ∃ m, (openIf K bd x.order).run w = .ok ((), m) ∧
    ∃ s, (Submit.state m.fam x.order (newRec x.order p b.now c.nextOrder bd) c').emit b
      { event .admitted c'.revision a with order := some x.order.id, provider := x.order.provider }
      = some s ∧ w' = { m with fam := s } := by
  isi_ok [Submit.exec, exists_unit]

theorem Submit.within (K b a x) : (Submit.exec K b a x).Within market := by
  unfold Submit.exec; effects [openIf_within]

theorem Submit.conserves {K b a x w w'} (h : (Submit.exec K b a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Submit.within K b a x).supply_eq rfl rfl rfl h

/-- The order owner is the transaction authority and the payload signer. -/
theorem Submit.authority {K b a x w w'} (h : (Submit.exec K b a x).run w = .ok ((), w')) :
    x.order.owner = a ∧ w.fam.op.signed x.order = true := by
  obtain ⟨_, hs, p, _, _, ha, _⟩ := (Submit.ok_iff ..).1 h
  exact ⟨ha, hs⟩

end Iroha.Isi.SorafsMarket.Book
