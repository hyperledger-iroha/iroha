import Iroha.Isi.SorafsPin.PinOrders

/-!
# Pin registration

`RegisterPinManifest`. Manifest decoding, its embedded validation and the chunker handle are opaque
facts of the submitted payload; the policy bounds, alias rules, accounting, lineage, placement and
the pin fee are concrete. The fee transfer's asset-family admission is `Env.feeAllowed`.
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

/-- The decoded manifest payload. -/
structure Manifest where
  digest : Nat
  cid : Nat
  profile : Nat
  chunkDigest : Nat
  bytes : Nat
  replicas : Nat
  cls : Cls
  retention : Nat
  /-- Length, canonical decoding, `validate_manifest`, root width and chunker handle. -/
  decodes : Bool

/-- `validate_pin_policy`. -/
def Config.policyOk (c : Config) (m : Manifest) : Bool :=
  decide (m.retention ≠ 0) && decide (c.minReplicas ≤ m.replicas) &&
  c.maxReplicas.all (fun x => decide (m.replicas ≤ x)) &&
  c.maxRetention.all (fun x => decide (m.retention ≤ x)) &&
  c.classes.all (fun cs => cs.contains m.cls)

def aliasPerm : Perm := unitPerm "CanBindSorafsAlias"

def within (u : Usage) (count bytes : Nat) : Bool := decide (u.count ≤ count) && decide (u.bytes ≤ bytes)

/-- Global usage after charging the new manifest. -/
def chargedGlobal (s : State) (bytes : Nat) : Option Usage :=
  match s.globalUsage with
  | some u => u.charge bytes
  | none => if s.pins.isEmpty then Usage.charge ⟨0, 0⟩ bytes else none

def chargedAuthority (s : State) (a : AccountId) (bytes : Nat) : Option Usage :=
  match s.usage a with
  | some u => u.charge bytes
  | none => if s.pins.all (fun e => e.2.submitter != a) then Usage.charge ⟨0, 0⟩ bytes else none

/-- The new pin's lineage and, for a successor, its parent's updated lineage. -/
def lineageFor (s : State) (d : Nat) : Option Nat → Option (Lineage × Option (Nat × Lineage))
  | none => some (⟨0, 0⟩, none)
  | some parent =>
    if parent = d then none else
    match s.pins.get parent, s.lineage parent with
    | some p, some l =>
      if p.status.label ≠ .approved then none else
      match l.child, l.addSuccessor with
      | some c, some l' =>
        if c.depth ≤ s.cfg.maxDepth ∧ l'.successors ≤ s.cfg.maxFanout then
          some (c, some (parent, l'))
        else none
      | _, _ => none
    | _, _ => none

/-- `prepare_pin_admission_accounting`. -/
def admission (s : State) (a : AccountId) (d : Nat) (parent : Option Nat) (bytes : Nat)
    (l : Label) : Option (Usage × Usage × Lineage × Option (Nat × Lineage)) := do
  let g ← chargedGlobal s bytes
  if within g s.cfg.maxManifests s.cfg.maxBytes then
    let u ← chargedAuthority s a bytes
    if within u s.cfg.maxManifestsPer s.cfg.maxBytesPer then
      let (c, up) ← lineageFor s d parent
      if s.marker l d = none then some (g, u, c, up) else none
    else none
  else none

/-- The record before its fee is attached. -/
def newPin (s : State) (a : AccountId) (m : Manifest) (b : Option Binding) (parent : Option Nat) :
    Pin :=
  { cid := m.cid, profile := m.profile, chunkDigest := m.chunkDigest, bytes := m.bytes,
    replicas := m.replicas, cls := m.cls, retention := m.retention, submitter := a,
    submitted := s.epoch, alias := b, successorOf := parent,
    status := if s.cfg.requireCouncil then .pending else .approved s.epoch,
    approved := if s.cfg.requireCouncil then none else some s.epoch,
    envelope := none, reason := none, fee := none }

def feeFor (s : State) (a : AccountId) (amount : Nat) : Fee :=
  ⟨a, s.cfg.feeAsset, s.cfg.treasury, amount⟩

/-- Everything `RegisterPinManifest` computes before the fee moves. -/
structure Plan where
  global : Usage
  usage : Usage
  lineage : Lineage
  parent : Option (Nat × Lineage)
  order : Option Order
  fee : Nat

/-- The state a successful registration writes. -/
def registered (s : State) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (p : Plan) : State :=
  let pin := { newPin s a m b parent with fee := some (feeFor s a p.fee) }
  { s with
    aliases := match b with
      | some x => if s.cfg.requireCouncil then s.aliases
        else bindAlias s.aliases x m.digest a s.epoch m.retention
      | none => s.aliases
    orders := match p.order with
      | some o => s.orders.put (autoId m.digest) o
      | none => s.orders
    pins := s.pins.put m.digest pin
    globalUsage := some p.global
    usage := upd s.usage a (some p.usage)
    lineage := match p.parent with
      | some (q, l) => upd (upd s.lineage m.digest (some p.lineage)) q (some l)
      | none => upd s.lineage m.digest (some p.lineage)
    expiry := fun e d => if e = m.retention ∧ d = m.digest then true else s.expiry e d
    marker := fun l d => if l = pin.status.label ∧ d = m.digest then some true else s.marker l d }

/-- The alias guard: permission, proof and uniqueness against every stored pin and binding. -/
def aliasGuard (a : AccountId) (m : Manifest) (b : Option Binding) : Prog State Unit := do
  let w ← view
  match b with
  | none => pure ()
  | some x => do
    requirePerm a aliasPerm
    require (x.ok m.cid w.fam.epoch m.retention) .verification
    require (aliasUnique w.fam x.name none) .alreadyExists

theorem aliasGuard_ok (a : AccountId) (m : Manifest) (b : Option Binding) (w w' : World State)
    (u : Unit) : (aliasGuard a m b).run w = .ok (u, w') ↔
      (∀ x, b = some x → w.authz.holds a aliasPerm = true ∧
        x.ok m.cid w.fam.epoch m.retention = true ∧ aliasUnique w.fam x.name none = true) ∧
      w' = w := by
  cases b with
  | none => isi_ok [aliasGuard]; simp
  | some x => isi_ok [aliasGuard]; simp [and_assoc]

theorem aliasGuard_within (a : AccountId) (m : Manifest) (b : Option Binding) :
    (aliasGuard a m b).Within Effects.transfers := by
  unfold aliasGuard; effects

/-- Automatic order of an immediately approved pin; `none` inside means "no order". -/
def orderPlan (s : State) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (digest : Nat) (encodes : Bool) : Option (Option Order) :=
  if s.cfg.requireCouncil then some none
  else (autoOrder s m.digest (newPin s a m b parent) a s.epoch digest encodes).map some

/-- `RegisterPinManifest`. -/
def Register.exec (env : Env) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (digest : Nat) (encodes : Bool) : Prog State Unit := do
  let w ← view
  let s := w.fam
  require m.decodes .malformed
  require (decide (s.epoch < m.retention)) .policy
  require (s.cfg.policyOk m) .policy
  aliasGuard a m b
  require (decide (parent ≠ some 0)) .malformed
  expectNone (s.pins.get m.digest) .alreadyExists
  let acc ← expect (admission s a m.digest parent m.bytes (newPin s a m b parent).status.label) .policy
  let order ← expect (orderPlan s a m b parent digest encodes) .policy
  let fee ← expect (s.schedule.pinFee m.cls m.bytes m.replicas s.epoch m.retention) .arithmetic
  require (env.feeAllowed s a fee) .policy
  move ⟨a, s.cfg.feeAsset, .global⟩ ⟨s.cfg.treasury, s.cfg.feeAsset, .global⟩ fee
  require (s.cfg.requireCouncil || b.all (fun x => aliasUnique s x.name (some m.digest))) .alreadyExists
  setFam (registered s a m b parent ⟨acc.1, acc.2.1, acc.2.2.1, acc.2.2.2, order, fee⟩)

structure Register.Guards (env : Env) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (digest : Nat) (encodes : Bool) (w : World State) (p : Plan) : Prop where
  decodes : m.decodes = true
  retention : w.fam.epoch < m.retention
  policy : w.fam.cfg.policyOk m = true
  alias : ∀ x, b = some x → w.authz.holds a aliasPerm = true ∧
    x.ok m.cid w.fam.epoch m.retention = true ∧ aliasUnique w.fam x.name none = true
  parentOk : parent ≠ some 0
  fresh : w.fam.pins.get m.digest = none
  admitted : admission w.fam a m.digest parent m.bytes (newPin w.fam a m b parent).status.label =
    some (p.global, p.usage, p.lineage, p.parent)
  ordered : orderPlan w.fam a m b parent digest encodes = some p.order
  priced : w.fam.schedule.pinFee m.cls m.bytes m.replicas w.fam.epoch m.retention = some p.fee
  feeAllowed : env.feeAllowed w.fam a p.fee = true
  aliasAgain : (w.fam.cfg.requireCouncil || b.all (fun x => aliasUnique w.fam x.name (some m.digest))) = true

theorem Register.exec_ok_iff (env : Env) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (digest : Nat) (encodes : Bool) (w w' : World State) :
    (Register.exec env a m b parent digest encodes).run w = .ok ((), w') ↔
      ∃ (p : Plan) (l : Ledger), Register.Guards env a m b parent digest encodes w p ∧
        w.ledger.move ⟨a, w.fam.cfg.feeAsset, .global⟩
          ⟨w.fam.cfg.treasury, w.fam.cfg.feeAsset, .global⟩ p.fee = .ok l ∧
        w' = { w with ledger := l, fam := registered w.fam a m b parent p } := by
  isi_ok [Register.exec, aliasGuard_ok, exists_eq_left]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, acc, h7, order, h8, fee, h9, h10, _, ⟨l, h11, rfl⟩, h12, h⟩
    refine ⟨⟨acc.1, acc.2.1, acc.2.2.1, acc.2.2.2, order, fee⟩, ⟨h1, h2, h3, h4, h5, h6, ?_, h8,
      h9, h10, ?_⟩, l, h11, h⟩
    · rw [h7]
    · simpa using h12
  · rintro ⟨p, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h12⟩, l, h11, h⟩
    refine ⟨h1, h2, h3, h4, h5, h6, _, h7, p.order, h8, p.fee, h9, h10, _, ⟨l, h11, rfl⟩, ?_, h⟩
    simpa using h12

theorem Register.exec_within (env : Env) (a : AccountId) (m : Manifest) (b : Option Binding)
    (parent : Option Nat) (digest : Nat) (encodes : Bool) :
    (Register.exec env a m b parent digest encodes).Within Effects.transfers := by
  unfold Register.exec; effects [aliasGuard_within _ _ _]

end Iroha.Isi.SorafsPin.Pin
