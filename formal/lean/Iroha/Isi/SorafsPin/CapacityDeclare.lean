import Iroha.Isi.SorafsPin.CapacityTypes

/-!
# Capacity declarations

`RegisterCapacityDeclaration`. Payload decoding and the metadata merge are opaque facts of the
payload (`decodes`, `stored`).
-/

namespace Iroha.Isi.SorafsPin.Capacity
open Pricing

structure Declaration where
  payload : Nat
  provider : Nat
  committed : Nat
  validFrom : Nat
  validUntil : Nat
  stake : Nat
  cls : Option Cls
  owner : Option AccountId
  profiles : List (Nat × Nat)
  /-- Bounded canonical decoding and `CapacityDeclarationV1::validate`. -/
  decodes : Bool
  /-- `merge_declaration_metadata_into_record` and `validate_stored_capacity_declaration`. -/
  stored : Bool

def Declaration.row (d : Declaration) : Pin.Capacity :=
  ⟨d.provider, d.committed, d.validFrom, d.validUntil, d.cls, d.profiles, d.stored⟩

/-- An order that occupies capacity before its pin is consulted. -/
def occupying (e : Pin.OrderId × Pin.Order) : Bool :=
  e.1.auto && (match e.2.status with | .pending | .completed _ => true | _ => false)

/-- `ensure_capacity_covers_active_automatic_allocations`. -/
def covers (s : Pin.State) (c : Pin.Capacity) : Bool :=
  s.orders.all (fun e => !occupying e || (match s.pins.get e.2.manifest with
    | none => false
    | some p => decide (p.status.label ≠ .approved) ||
      (Pin.autoSound e.2.manifest p e.1 e.2 &&
        (!(e.2.assignments.any (fun a => a.1 == c.provider)) ||
          (c.profileGib p e.2.issued e.2.deadline).any Option.isSome)))) &&
  Pin.autoOrdersOk s && Pin.allocationsFit s &&
  (s.orders.filter (Pin.activeAuto s)).all (fun e =>
    !(e.2.assignments.any (fun a => a.1 == c.provider)) ||
    decide (Pin.allocated s c.provider e.2.profile ≤
      ((c.profiles.find? (fun x => x.1 == e.2.profile)).map Prod.snd).getD 0))

/-- `verified_provider_bond`. -/
def bond (s : State) (provider : Nat) (owner : AccountId) (committed : Nat) : Option Nat :=
  match s.reserve provider with
  | none => none
  | some r =>
    if s.reservePolicy = true ∧ r.owner = owner ∧ committed ≤ r.capacity ∧
        s.custodyReserved ≤ s.custodySpendable ∧ r.debt ≤ r.balance then some (r.balance - r.debt)
    else none

/-- The credit projection matches the owner-funded reserve and covers the stake. -/
def creditOk (c : Credit) (bonded stake : Nat) : Bool :=
  c.keyOk && representable (c.bonded + c.slashed) && decide (c.bonded + c.slashed = bonded) &&
  decide (c.bonded ≠ 0) && decide (stake ≤ c.bonded) && decide (c.required ≤ c.bonded)

def declared (s : State) (d : Declaration) (o : AccountId) : State :=
  { s with
    pin := { s.pin with capacity := s.pin.capacity.put d.provider d.row }
    decls := Pin.upd s.decls d.provider (some ⟨d.payload, s.pin.epoch, o⟩)
    ledgers := Pin.upd s.ledgers d.provider
      (some { s.ledger d.provider with declared := d.committed, updated := s.pin.epoch }) }

/-- `RegisterCapacityDeclaration`. -/
def Declare.exec (a : AccountId) (d : Declaration) : Prog State Unit := do
  require d.decodes .malformed
  require d.cls.isSome .malformed
  let o ← expect d.owner .malformed
  let w ← view
  let s := w.fam
  require (decide (s.pin.epoch ≤ d.validUntil)) .policy
  require d.stored .malformed
  require (covers s.pin d.row) .policy
  let owner ← expect (s.pin.owners d.provider) .notFound
  require (owner == a) .unauthorized
  require (o == owner) .unauthorized
  let b ← expect (bond s d.provider owner d.committed) .policy
  let c ← expect (s.credit d.provider) .notFound
  require (creditOk c b d.stake) .policy
  setFam (declared s d o)

structure Declare.Guards (s : State) (a : AccountId) (d : Declaration) (b : Nat) (c : Credit) :
    Prop where
  decodes : d.decodes = true
  cls : d.cls.isSome = true
  owner : d.owner = some a
  live : s.pin.epoch ≤ d.validUntil
  stored : d.stored = true
  covers : covers s.pin d.row = true
  registered : s.pin.owners d.provider = some a
  bond : bond s d.provider a d.committed = some b
  credit : s.credit d.provider = some c
  funded : creditOk c b d.stake = true

theorem Declare.exec_ok_iff (a : AccountId) (d : Declaration) (w w' : World State) :
    (Declare.exec a d).run w = .ok ((), w') ↔
      ∃ b c, Declare.Guards w.fam a d b c ∧ w' = { w with fam := declared w.fam d a } := by
  isi_ok [Declare.exec]
  constructor
  · rintro ⟨h1, h2, o, h3, h4, h5, h6, w1, h7, rfl, rfl, b, h9, c, h10, h11, h⟩
    exact ⟨⟨b, c, ⟨h1, h2, h3, h4, h5, h6, h7, h9, h10, h11⟩⟩, h⟩
  · rintro ⟨⟨b, c, ⟨h1, h2, h3, h4, h5, h6, h7, h9, h10, h11⟩⟩, h⟩
    exact ⟨h1, h2, a, h3, h4, h5, h6, a, h7, rfl, rfl, b, h9, c, h10, h11, h⟩

theorem Declare.exec_within (a : AccountId) (d : Declaration) :
    (Declare.exec a d).Within Effects.tables := by
  unfold Declare.exec; effects

variable {a : AccountId} {d : Declaration} {w w' : World State}

/-- Only the governance-registered owner declares capacity. -/
theorem Declare.authority (h : (Declare.exec a d).run w = .ok ((), w')) :
    w.fam.pin.owners d.provider = some a ∧ d.owner = some a := by
  obtain ⟨b, c, g, _⟩ := (Declare.exec_ok_iff ..).1 h
  exact ⟨g.registered, g.owner⟩

/-- The declared stake is covered by an unslashed bond that the reserve family really holds. -/
theorem Declare.funded (h : (Declare.exec a d).run w = .ok ((), w')) :
    ∃ c r, w.fam.credit d.provider = some c ∧ w.fam.reserve d.provider = some r ∧ r.owner = a ∧
      c.bonded + c.slashed + r.debt = r.balance ∧ d.stake ≤ c.bonded ∧ c.required ≤ c.bonded ∧
      0 < c.bonded ∧ d.committed ≤ r.capacity ∧ w.fam.custodyReserved ≤ w.fam.custodySpendable := by
  obtain ⟨b, c, g, _⟩ := (Declare.exec_ok_iff ..).1 h
  have hb := g.bond
  have hf := g.funded
  unfold bond at hb
  split at hb
  · cases hb
  · rename_i r hr
    split at hb
    · rename_i hc
      cases hb
      simp only [creditOk, Bool.and_eq_true, decide_eq_true_eq] at hf
      refine ⟨c, r, g.credit, hr, hc.2.1, ?_, hf.1.2, hf.2, ?_, hc.2.2.1, hc.2.2.2.1⟩ <;> omega
    · cases hb

/-- A renewed declaration still covers every replica already promised to the provider. -/
theorem Declare.covers_orders (h : (Declare.exec a d).run w = .ok ((), w')) {id : Pin.OrderId}
    {o : Pin.Order} (hm : (id, o) ∈ w.fam.pin.orders) (ha : Pin.activeAuto w.fam.pin (id, o) = true)
    (hp : ∃ x ∈ o.assignments, x.1 = d.provider) :
    Pin.allocated w.fam.pin d.provider o.profile ≤
      ((d.profiles.find? (fun x => x.1 == o.profile)).map Prod.snd).getD 0 := by
  obtain ⟨b, c, g, _⟩ := (Declare.exec_ok_iff ..).1 h
  have hc := g.covers
  simp only [covers, Bool.and_eq_true, List.all_eq_true] at hc
  have := hc.2 (id, o) (List.mem_filter.2 ⟨hm, ha⟩)
  obtain ⟨x, hx, he⟩ := hp
  have hany : (o.assignments.any fun a => a.1 == d.provider) = true :=
    List.any_eq_true.2 ⟨x, hx, by simp [he]⟩
  simpa [Declaration.row, hany] using this

/-- Nothing but the declaration rows and the ledger's declared total and update second changes. -/
theorem Declare.frame (h : (Declare.exec a d).run w = .ok ((), w')) :
    w'.fam.credit = w.fam.credit ∧
    (w'.fam.ledger d.provider).storageFee = (w.fam.ledger d.provider).storageFee ∧
    (w'.fam.ledger d.provider).utilised = (w.fam.ledger d.provider).utilised ∧
    (w'.fam.ledger d.provider).declared = d.committed ∧
    (w'.fam.ledger d.provider).lastEnd = (w.fam.ledger d.provider).lastEnd ∧
    ∀ q, q ≠ d.provider → w'.fam.ledgers q = w.fam.ledgers q := by
  obtain ⟨b, c, g, rfl⟩ := (Declare.exec_ok_iff ..).1 h
  refine ⟨rfl, ?_, ?_, ?_, ?_, fun q hq => by simp [declared, hq]⟩ <;> simp [declared, State.ledger]

end Iroha.Isi.SorafsPin.Capacity
