import Iroha.Isi.Governance.EconomicLoan

/-! Revisions, immutable mandates and the checked publication plan of a fresh operation. -/

namespace Iroha.Isi.Governance.Economic

/-- Only parliamentary enactment can install a successor to an existing mandate. -/
inductive Succession where
  | amend | suspend | resume | terminate | transfer
  deriving DecidableEq

/-- Manager check at enactment, separate from proposing a motion. A retained productive
order requires the same manager at release and at the subsequent supply check. -/
def Book.allowsManager (b : Book) (action : Succession) (next : Terms) : Bool :=
  match action with
  | .transfer => b.terminated && next.manager != b.current.manager
  | _ => !b.terminated && next.manager == b.current.manager

theorem manager_change_requires_termination_and_transfer
    {b : Book} {action : Succession} {next : Terms}
    (accepted : b.allowsManager action next = true) (changed : next.manager ≠ b.current.manager) :
    b.terminated = true ∧ action = .transfer := by
  cases action <;> simp [Book.allowsManager, changed] at accepted ⊢
  exact accepted

def retained (e : Env) (s : State) (facility id : Nat) : Option Terms := do
  let (m, certificate) ← s.mandates id
  guard (m.id == id && m.facility == facility && e.certificate m certificate)
  return m

def covered (b : Book) : Bool :=
  b.civicBalance + (if b.funded then b.current.administration else 0) ≤ b.custody

def current (e : Env) (s : State) (facility : Nat) (b : Book) : Bool :=
  retained e s facility b.current.id == some b.current && e.bookValid b && covered b &&
    b.terminatedThrough ≤ b.current.sequence &&
    (b.terminatedThrough == b.current.sequence) == b.terminated

def actor (e : Env) (r : Request) (s : State) : Bool :=
  match r.action with
  | .createEconomicAttempt p => p.recusals.contains r.signer
  | .apply c => c.producer == r.signer
  | .fundAdministration => (s.books r.facility).any (·.current.manager == r.signer)
  | .observe x => (s.books r.facility).any (fun b =>
      b.current.publisher == r.signer && x.publisher == r.signer)
  | .civic cmd => (s.books r.facility).any (fun b =>
      b.civic.any (fun old => (e.civic b.current r.signer old cmd).isSome))
  | _ => (s.loans r.business).any fun l =>
      (retained e s r.facility r.mandate).any fun m => role r m l

def encumbered (st : Stage) :=
  [Stage.reserved, .working, .current, .workout, .impaired].contains st

def order (e : Env) (r : Request) (s : State) (b : Book) :
    Option (State × Book × List Cash) := do
  let old := s.loans r.business
  if let .apply c := r.action then
    guard (old.isNone && r.prior == 0 && c.order == r.business && c.mandate == r.mandate)
    guard (b.current.id == r.mandate && b.admits e.height && b.funded)
    guard (c.order != r.facility && (b.current.funding == .subscribed || b.current.funding == .productive))
    guard (e.commitment b.current c && e.height < c.quoteUntil && b.live < u64Max)
    let l : Loan := { c, rows := c.schedule.map fun claim => { claim }, revision := 1 }
    guard l.valid
    return ({ s with loans := put s.loans r.business (some l) }, { b with live := b.live + 1 }, [])
  let l ← old
  let m ← retained e s r.facility r.mandate
  guard (m.root == b.current.root && m.currency == b.current.currency &&
    m.scale == b.current.scale && m.funding == b.current.funding)
  guard (l.valid && e.commitment m l.c && l.revision < u64Max)
  let owner := (r.facility, r.business)
  let held := encumbered l.stage
  if held then
    guard (s.titles l.c.title == some owner && l.c.schedule.all fun c => s.claims c.id == some owner)
  else if r.action == .subscribe || r.action == .reserve then
    guard ((s.titles l.c.title).isNone && l.c.schedule.all fun c => (s.claims c.id).isNone)
  let (stepped, legs) ← decideOrder e r b m l
  let (next, cash) ← finish stepped legs
  guard next.valid
  let totals ← e.account b r old next
  let closed := next.stage == .closed
  guard (!closed || b.live > 0)
  let titles := if r.action == .reserve then put s.titles l.c.title (some owner)
    else if closed && held then put s.titles l.c.title none else s.titles
  let claims := if r.action == .reserve then
      fun id => if l.c.schedule.any (·.id == id) then some owner else s.claims id
    else s.claims
  let loans := put s.loans r.business (some {next with revision := l.revision + 1})
  return ({s with loans, titles, claims}, {b with totals, live := if closed then b.live - 1 else b.live}, cash)

def facility (e : Env) (r : Request) (s : State) (b : Book) :
    Option (State × Book × List Cash) := do
  guard (r.mandate == b.current.id && r.prior == b.revision)
  match r.action with
  | .fundAdministration =>
    guard (b.admits e.height && !b.funded)
    return (s, {b with funded := true}, [.lock b.current.administration])
  | .observe x =>
    guard (x.version > 0 && x.evidence != 0 && x.available ≤ e.height && e.height < x.expires)
    guard (b.vintage.all fun v => decide (x.quarter = v.quarter + 1) ||
      (x.quarter == v.quarter && x.version > v.version))
    let totals ← e.observe b x
    return (s, {b with vintage := some x, totals}, [])
  | .civic cmd =>
    guard (e.height ≥ b.current.starts && (b.admits e.height || !e.civicNeedsAdmission cmd))
    let (next, balance, leg) ← e.civic b.current r.signer (← b.civic) cmd
    -- Replace the opening civic escrow already contained in gross custody.
    guard (b.civicBalance ≤ b.custody && b.custody - b.civicBalance + balance ≤ u64Max)
    let reconciled : Bool := match leg with
      | none => balance == b.civicBalance
      | some (.lock n) => n > 0 && balance == b.civicBalance + n
      | some (.pay _ n) => n > 0 && b.civicBalance == balance + n
    guard reconciled
    return (s, {b with civic := some next, civicBalance := balance}, leg.toList.map Escrow.toCash)
  | _ => none

/-- Checked minor units. The currency scale is fixed across each ledger projection. -/
def account (balance : Nat) (leg : Cash) : Option Nat := do
  match leg with
  | .lock n => guard (0 < n && balance + n ≤ u64Max); return balance + n
  | .pay _ n | .retire n => guard (0 < n && n ≤ balance); return balance - n
  | .issue _ n => guard (0 < n && n ≤ u64Max); return balance

/-- Convert minor units at the immutable mandate scale to the Core ledger's 10^-28 units. -/
def Terms.units (m : Terms) (n : Nat) := n * 10 ^ (maxScale - m.scale)

def Terms.key (m : Terms) (a : AccountId) : AssetKey := ⟨a, m.currency, .global⟩

inductive Change where
  | openVault (a : AccountId)
  | move (src dst : AssetKey) (q : Nat)
  | issue (dst : AssetKey) (q : Nat)
  | retire (src : AssetKey) (q : Nat)

def Change.event : Change → LedgerEvent
  | .openVault a => .account a true
  | .move src dst q => .move src dst q
  | .issue dst q => .mint dst q
  | .retire src q => .burn src q

def payment (e : Env) (a : AccountId) (m : Terms) (leg : Cash) : Option Change := do
  let vault := m.key m.escrow
  match leg with
  | .lock n => return .move (m.key a) vault (m.units n)
  | .pay p n => guard (!e.protocol p); return .move vault (m.key p) (m.units n)
  | .issue p n =>
    guard (!e.protocol p && m.funding == .productive && a == m.manager && e.owner m.currency == a)
    return .issue (m.key p) (m.units n)
  | .retire n => guard (m.funding == .productive); return .retire vault (m.units n)

def adjust (m : Terms) (supply : Nat) (leg : Cash) : Option Nat := do
  match leg with
  | .issue _ n => return supply + m.units n
  | .retire n => guard (m.units n ≤ supply); return supply - m.units n
  | _ => return supply

structure Draft where
  next : State
  changes : List Change
  closing : Option (AssetKey × Nat × Nat)

def Draft.balanced (d : Draft) (l : Ledger) : Bool :=
  d.closing.all fun (vault, balance, supply) =>
    l.amount vault == balance && l.supply vault.definition == supply

/-- No authority can be installed here. Only the G3 owner can alter retained mandates. -/
def publish (r : Request) (s : State) (d : Draft) : State :=
  { d.next with mandates := s.mandates, receipts := put s.receipts r.operation (some r) }

def prepare (e : Env) (r : Request) (w : World State) : Option Draft := do
  guard (e.parentsReadable r)
  let s := w.fam
  let old := s.books r.facility
  guard (old.all (current e s r.facility))
  if let .createEconomicAttempt p := r.action then
    -- Servicing advances the book revision independently of the mandate sequence.
    let revision := (old.map (·.revision)).getD 0
    let sequence := (old.map (·.current.sequence)).getD 0
    guard (r.business == r.facility && r.facility == p.facility && p.mandate == r.mandate)
    guard (r.prior == revision && sequence < u64Max && p.sequence == sequence + 1)
    guard (p.predecessor == old.map (·.current.id))
    let admission ← e.admit s.parliament p
    let parliament ← admission.create p
    return ⟨{s with parliament}, [], none⟩
  let b ← old
  let m := b.current
  guard (m.root == e.root && b.revision < u64Max)
  let (rows, next, legs) ← if r.business == r.facility then facility e r s b else order e r s b
  let custody ← legs.foldlM account b.custody
  let finalBook := { next with revision := b.revision + 1, custody }
  guard (covered finalBook && e.bookValid finalBook)
  let vault := m.key m.escrow
  guard (m.scale ≤ maxScale && w.ledger.spec m.currency == some ⟨some m.scale⟩)
  guard (e.registered m && w.ledger.amount vault == m.units b.custody)
  guard (legs.all fun leg => match leg with
    | .issue p _ | .pay p _ => w.ledger.account p
    | _ => true)
  let mut changes ← legs.mapM (payment e r.signer m)
  if !legs.isEmpty && !w.ledger.account m.escrow then
    changes := .openVault m.escrow :: changes
  let supply ← legs.foldlM (adjust m) (w.ledger.supply m.currency)
  let updated := {rows with books := put s.books r.facility (some finalBook)}
  return ⟨updated, changes, some (vault, m.units custody, supply)⟩

end Iroha.Isi.Governance.Economic
