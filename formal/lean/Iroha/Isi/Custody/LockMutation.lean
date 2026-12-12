import Iroha.Isi.Custody.LockPayment

/-! Native draw, cancel and expiry, including the controller corridor. The complete balance
effects here refer to the shared movement projection. Escrow record, reverse indexes, retained
capture and timestamps are included. Consensus-visible release/cancel/expiry events are omitted.
A lock pinned by a registered private-settlement bundle is refused, like an orderbook lock. -/
namespace Iroha.Isi.Custody.Locks

def ordinary : Corridor → Bool
  | .ordinary => true | .controlled _ => false

def positiveInput : Mode → Bool
  | .draw q _ => q != 0 | .cancel expected => expected != 0 | .expire => true

def mayMutate (r : Escrow.Row) (c : Corridor) (a : AccountId) : Mode → Bool
  | .draw .. => (r.releaseAuthority.orElse (fun _ => r.buyer)) == some a
  | .cancel _ => !ordinary c || r.seller == a
  | .expire => true

def destination (l : Ledger) (now : Nat) (r : Escrow.Row) : Mode → Option AccountId
  | .draw q expected => do
    let spec ← l.spec r.definition
    guard (spec.admits q)
    guard (spec.admits expected)
    guard (r.remaining == expected)
    guard (q ≤ r.remaining)
    r.buyer
  | .cancel expected => do
    let spec ← l.spec r.definition
    guard (spec.admits expected)
    guard (r.remaining == expected)
    return r.seller
  | .expire => do
    let expiry ← r.expires
    guard (expiry ≤ now)
    return r.seller

def debit (r : Escrow.Row) : Mode → Nat
  | .draw q _ => q | _ => r.remaining

def successor (r : Escrow.Row) (now : Nat) (m : Mode) : Option Escrow.Row := do
  match m with
  | .draw q _ =>
    let left ← checkedSub r.remaining q
    return if left == 0 then {r with remaining := left, status := .drawnDown, closed := some now}
      else {r with remaining := left}
  | .cancel _ => return {r with remaining := 0, status := .cancelled, closed := some now}
  | .expire => return {r with remaining := 0, status := .expired, closed := some now}

def writeRow (s : State) (r : Escrow.Row) (prep : Option (Option Capture.Retained) := none) :
    Option State :=
  (Escrow.written s.escrow r prep).map (fun e => {s with escrow := e})

theorem write_rows {s s' r prep} (h : writeRow s r prep = some s') :
    s'.escrow.tables.rows = Escrow.put s.escrow.tables.rows r.id (some r) := by
  obtain ⟨e,he,rfl⟩ := Option.map_eq_some_iff.mp h
  exact Escrow.written_rows he

structure Plan where
  previous : Escrow.Row
  legs : List Leg

def plan (s : State) (l : Ledger) (a : AccountId) (c : Corridor) (id : Escrow.Id) (m : Mode) :
    Option Plan := do
  let route ← controller c s l a id m
  guard (positiveInput m)
  let r ← s.escrow.tables.rows id
  guard (r.kind == .lock)
  guard ((s.orderMarker id).isNone)
  guard ((s.channelMarker id).isNone)
  guard (!s.pinned id)
  guard (r.status == .locked)
  guard (mayMutate r c a m)
  let dst ← destination l s.escrow.context.now r m
  let legs ← payout s l r dst (debit r m) route
  return ⟨r,legs⟩

theorem plan_ok {s l a c id m p} : plan s l a c id m = some p ↔
    ∃ route, controller c s l a id m = some route ∧ positiveInput m = true ∧
      s.escrow.tables.rows id = some p.previous ∧ p.previous.kind = .lock ∧
      s.orderMarker id = none ∧ s.channelMarker id = none ∧ s.pinned id = false ∧
      p.previous.status = .locked ∧
      mayMutate p.previous c a m = true ∧ ∃ dst,
      destination l s.escrow.context.now p.previous m = some dst ∧
      payout s l p.previous dst (debit p.previous m) route = some p.legs := by
  cases p
  simp only [plan,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq,
    Plan.mk.injEq, beq_iff_eq, Option.isNone_iff_eq_none]
  simp [guard,pure,failure]
  grind

def mutate (a : AccountId) (c : Corridor) (id : Escrow.Id) (m : Mode) : Prog State Unit := do
  let w ← view
  let p ← expect (plan w.fam w.ledger a c id m) .policy
  movements w.fam.escrow.context.kernel p.previous.definition p.legs
  let r ← expect (successor p.previous w.fam.escrow.context.now m) .arithmetic
  let s ← expect (writeRow w.fam r) .policy
  setFam s

theorem mutate_ok {a c id m} {w w' : World State} :
    (mutate a c id m).run w = .ok ((),w') ↔
    ∃ p, plan w.fam w.ledger a c id m = some p ∧ ∃ l,
      Moved w.fam.escrow.context.kernel p.previous.definition p.legs w.ledger l ∧
        ∃ r, successor p.previous w.fam.escrow.context.now m = some r ∧
        ∃ s, writeRow w.fam r = some s ∧ w' = ⟨l,w.authz,s⟩ := by
  isi_ok [mutate,movements_ok]
  constructor
  · rintro ⟨p,hp,_,⟨l,hl,rfl⟩,r,hr,s,hs,rfl⟩
    exact ⟨p,hp,l,hl,r,hr,s,hs,rfl⟩
  · rintro ⟨p,hp,l,hl,r,hr,s,hs,rfl⟩
    exact ⟨p,hp,_,⟨l,hl,rfl⟩,r,hr,s,hs,rfl⟩

theorem mutate_within (a c id m) : (mutate a c id m).Within Effects.transfers := by
  unfold mutate; effects [movements_within rfl]

theorem mutate_supply {a c id m} {w w' : World State}
    (h : (mutate a c id m).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  (mutate_within a c id m).supply_eq rfl rfl rfl h

theorem mutate_authority {a c id m} {w w' : World State}
    (h : (mutate a c id m).run w = .ok ((),w')) :
    ∃ r, w.fam.escrow.tables.rows id = some r ∧ r.status = .locked ∧ mayMutate r c a m = true ∧
      ∀ pins, c = .controlled pins → ∃ t f, existing w.fam id = some t ∧
      authenticate w.fam.contract w.ledger a t = some f ∧ f.subject = a ∧ f.address = t.controller := by
  obtain ⟨p,hp,_⟩ := mutate_ok.mp h
  obtain ⟨route,hc,_,hr,_,_,_,_,hs,ha,_⟩ := plan_ok.mp hp
  refine ⟨_,hr,hs,ha,?_⟩
  rintro pins rfl
  exact controller_authority hc

/-- A lock pinned by a registered private-settlement bundle cannot be drawn down, cancelled or
expired in either corridor. -/
theorem pinned_no_mutation {a c id m} {w w' : World State} (hp : w.fam.pinned id = true) :
    (mutate a c id m).run w ≠ .ok ((),w') := by
  intro h
  obtain ⟨p,hpl,_⟩ := mutate_ok.mp h
  obtain ⟨_,_,_,_,_,_,_,hn,_⟩ := plan_ok.mp hpl
  rw [hp] at hn
  cases hn

/-- A terminal record cannot perform another draw, cancel, or expiry in either corridor. -/
theorem terminal_no_mutation {r : Escrow.Row} {a c id m} {w w' : World State}
    (hr : w.fam.escrow.tables.rows id = some r) (ht : r.status ≠ .locked) :
    (mutate a c id m).run w ≠ .ok ((),w') := by
  intro h
  obtain ⟨_,hr',hs,_⟩ := mutate_authority h
  rw [hr] at hr'
  cases hr'
  exact ht hs

theorem successor_budget {r r' now m} (h : successor r now m = some r') :
    r'.id = r.id ∧ r'.amount = r.amount ∧ r'.remaining + debit r m = r.remaining := by
  cases m with
  | cancel _ => simp [successor] at h; subst r'; simp [debit]
  | expire => simp [successor] at h; subst r'; simp [debit]
  | draw q e =>
    simp only [successor,Option.bind_eq_bind,Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq] at h
    obtain ⟨n,hn,he⟩ := h
    obtain ⟨hle,_,rfl⟩ := checkedSub_eq_some.mp hn
    split at he <;> subst r' <;> simp [debit] <;> omega

end Iroha.Isi.Custody.Locks
