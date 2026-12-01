import Iroha.Isi.Custody.EscrowPayout

/-! Native marketplace and conditional opening projections. Both create custody if needed,
fund the derived account, then publish escrow, indexes, scope and capture atomically. -/
namespace Iroha.Isi.Custody.Escrow

structure Terms where
  id : Id
  asset : AssetDefId
  amount : Nat
  evidence : List Nat

inductive Mode where
  | market
  | conditional (beneficiary : AccountId) (conditions : List Condition) (expiry : Nat)

structure Prepared where
  row : Row
  cap : Option Capture.Retained
  limit : Option Nat
  checkUid : Bool

def initial (t : Terms) (a : AccountId) (c : Context) : Row :=
  {id := t.id, seller := a, definition := t.asset, amount := t.amount,
   custody := c.custodyFor t.id t.asset, status := .openOffer, kind := .marketplace,
   remaining := t.amount, evidence := t.evidence, created := c.now}

def prepareFresh (w : World State) (m : Mode) (t : Terms) (a : AccountId) : Option Prepared := do
  guard (!orderbookId t.id)
  guard (!controlledId t.id)
  guard (w.fam.tables.rows t.id).isNone
  -- Both public openers construct a global AssetId from the signing account and definition.
  guard (t.amount != 0)
  let base := initial t a w.fam.context
  match m with
  | .market =>
    let spec ← w.ledger.spec t.asset
    guard (spec.admits t.amount)
    guard (w.ledger.account a)
    guard (w.ledger.spec t.asset).isSome
    let cap ← prepareCapture w.fam base .marketplace
    return ⟨base,cap,none,false⟩
  | .conditional b cs expiry =>
    guard (!cs.isEmpty && cs.length ≤ 64)
    guard (t.evidence.length ≤ 64)
    guard (w.fam.context.now < expiry)
    let e ← deadline w.ledger w.fam.context.now expiry cs
    let spec ← w.ledger.spec t.asset
    guard (spec.admits t.amount)
    guard (w.ledger.account a)
    guard (w.ledger.account b)
    let r := {base with
      buyer := some b, status := .locked, kind := .conditional
      expires := some e, conditions := cs.map (fun c => ⟨c,none,none⟩)}
    let cap ← prepareCapture w.fam r .conditional
    let lim ← ceiling w.fam.uid w.fam.tables w.ledger r
    return ⟨r,cap,lim,true⟩

def existingCustody (t : Tables) (d : AssetDefId) (a : AccountId) : Bool :=
  t.rowKeys.any (fun id => (t.rows id).any (fun r => r.definition == d && r.custody == a))

def funded (s : State) (r : Row) (l l' : Ledger) : Prop :=
  r.custody = s.context.custodyFor r.id r.definition ∧ s.tables.rows r.id = none ∧
  s.context.fundingEncoding r.id (sourceKey r r.seller) (sourceKey r r.custody) r.amount = true ∧
  existingCustody s.tables r.definition r.seller = false ∧
  Moved s.context.kernel "NativeEscrowFunding" r.definition r.seller r.custody r.amount l l'

def fund (s : State) (r : Row) : Prog State Unit := do
  require (r.custody == s.context.custodyFor r.id r.definition) .policy
  expectNone (s.tables.rows r.id) .policy
  require (s.context.fundingEncoding r.id (sourceKey r r.seller) (sourceKey r r.custody) r.amount) .malformed
  require (!existingCustody s.tables r.definition r.seller) .policy
  kernelMove s.context.kernel "NativeEscrowFunding" r.definition r.seller r.custody r.amount

theorem fund_ok {s : State} {r : Row} {w w' : World State} {u : Unit} :
    (fund s r).run w = .ok (u,w') ↔ ∃ l, funded s r w.ledger l ∧ w' = {w with ledger := l} := by
  isi_ok [fund,funded,move_ok]

def fresh (m : Mode) (t : Terms) (a : AccountId) : Prog State Unit := do
  let w ← view
  let p ← expect (prepareFresh w m t a) .policy
  ensureAccount p.row.custody
  fund w.fam p.row
  let middle ← view
  require (!p.checkUid || checkOpening w.fam.uid w.fam.tables middle.ledger p.row p.limit) .policy
  write p.row (some p.cap)

def FreshSuccess (w w' : World State) (m : Mode) (t : Terms) (a : AccountId) : Prop :=
  ∃ p, prepareFresh w m t a = some p ∧
    (∃ algos, w.fam.context.allowedAlgorithms = some algos ∧ "Ed25519" ∈ algos) ∧
    ∃ l, funded w.fam p.row (withAccount w.ledger p.row.custody) l ∧
      (!p.checkUid || checkOpening w.fam.uid w.fam.tables l p.row p.limit) = true ∧
      ∃ s, written w.fam p.row (some p.cap) = some s ∧ w' = ⟨l,w.authz,s⟩

theorem fresh_ok {m t a} {w w' : World State} :
    (fresh m t a).run w = .ok ((),w') ↔ FreshSuccess w w' m t a := by
  isi_ok [fresh,FreshSuccess,ensure_ok,fund_ok,write_ok]
  constructor
  · rintro ⟨p,hp,ha,_,⟨l,hl,rfl⟩,hc,s,hs,rfl⟩
    exact ⟨p,hp,ha,l,hl,hc,s,hs,rfl⟩
  · rintro ⟨p,hp,ha,l,hl,hc,s,hs,rfl⟩
    exact ⟨p,hp,ha,_,⟨l,hl,rfl⟩,hc,s,hs,rfl⟩

def openingEffects : Effects := {fam := true,moves := true,registers := true}

theorem fresh_within (m t a) : (fresh m t a).Within openingEffects := by
  unfold fresh fund; effects [ensure_within rfl, kernelMove_within rfl,write_within rfl]

theorem fresh_conservation {m t a} {w w' : World State} (h : (fresh m t a).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply :=
  (fresh_within _ _ _).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.Escrow
