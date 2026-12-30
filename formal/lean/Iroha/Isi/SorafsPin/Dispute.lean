import Iroha.Isi.SorafsPin.Common

/-!
# Capacity disputes

`RegisterCapacityDispute` and `ResolveSorafsCapacityDispute`. The reputation journal is modelled by
its logical content: one opened and at most one terminal entry per dispute, plus the sequence. The
integrity of the stored event chain (`validate_journal_head`, `prepare_validated_entry` refusals on
heights, indexes and encodings) and entry canonicality are opaque.
-/

namespace Iroha.Isi.SorafsPin.Dispute

inductive Status where
  | pending
  | resolved (epoch outcome notes : Nat)
  deriving DecidableEq

structure Dispute where
  provider : Nat
  complainant : Nat
  order : Option Nat
  kind : Nat
  submitted : Nat
  evidence : Nat
  /-- Description, remedy, media fields and payload bytes. -/
  rest : Nat
  status : Status
  deriving DecidableEq

structure Opened where
  recordedBy : AccountId
  policy : Nat
  provider : Nat
  kind : Nat
  evidence : Nat
  submittedMs : Nat
  deriving DecidableEq

structure Terminal where
  recordedBy : AccountId
  policy : Nat
  outcome : Nat
  resolvedMs : Nat
  decision : Nat
  rationale : Nat
  deriving DecidableEq

structure Policy where
  digest : Nat
  recorder : AccountId
  activatedMs : Nat

structure State where
  nowMs : Nat
  declared : Nat → Bool
  owners : Nat → Option AccountId
  orders : Nat → Bool
  policy : Option Policy
  disputes : Nat → Option Dispute
  opened : Nat → Option Opened
  terminal : Nat → Option Terminal
  /-- Last journal sequence. -/
  sequence : Nat

structure Env where
  /-- `validate_journal_head`. -/
  journal : State → Bool
  /-- `prepare_validated_entry` accepts the next event. -/
  appends : State → Bool

/-- The decoded dispute payload. -/
structure Payload where
  hash : Nat
  provider : Nat
  complainant : Nat
  order : Option Nat
  kind : Nat
  submitted : Nat
  evidence : Nat
  rest : Nat
  ok : Bool

/-- Caller-supplied summary fields. -/
structure Claim where
  id : Nat
  provider : Nat
  complainant : Nat
  order : Option Nat

def upd {κ α : Type} [DecidableEq κ] (f : κ → α) (k : κ) (v : α) : κ → α :=
  fun k' => if k' = k then v else f k'

@[simp] theorem upd_apply {κ α : Type} [DecidableEq κ] (f : κ → α) (k j : κ) (v : α) :
    upd f k v j = if j = k then v else f j := rfl

def Payload.record (x : Payload) : Dispute :=
  ⟨x.provider, x.complainant, x.order, x.kind, x.submitted, x.evidence, x.rest, .pending⟩

/-- `capacity_dispute_immutable_fields_match`. -/
def Dispute.same (d e : Dispute) : Bool := decide ({ d with status := .pending } = { e with status := .pending })

/-- `opened_dispute_entry` finds an entry that agrees with the record. -/
def agrees (d : Dispute) (o : Opened) (t : Option Terminal) : Bool :=
  o.provider == d.provider && o.kind == d.kind && o.evidence == d.evidence &&
  o.submittedMs / 1000 == d.submitted &&
  (match d.status, t with
    | .pending, none => true
    | .resolved e out n, some x => x.outcome == out && x.resolvedMs / 1000 == e && x.rationale == n
    | _, _ => false)

def openedFor (s : State) (id : Nat) (d : Dispute) : Option Opened :=
  match s.opened id with
  | some o => if agrees d o (s.terminal id) then some o else none
  | none => none

/-- `validate_provider_binding`. -/
def bound (w : World State) (p : Nat) : Bool :=
  w.fam.declared p && (w.fam.owners p).any (fun o => w.ledger.account o)

def filePerm : Perm := unitPerm "CanFileSorafsCapacityDispute"
def resolvePerm : Perm := unitPerm "CanResolveSorafsCapacityDispute"

def Payload.claimOk (x : Payload) (c : Claim) : Bool :=
  x.ok && c.id == x.hash && c.provider == x.provider && c.complainant == x.complainant &&
  decide (c.order = x.order) && (decide (x.kind ≠ 1) || x.order.isSome)

/-- `append_capacity_dispute_opened` accepts, for a pending record and no earlier entry. -/
def openOk (env : Env) (w : World State) (a : AccountId) (x : Payload) (p : Policy) : Bool :=
  env.journal w.fam && (w.fam.opened x.hash).isNone &&
  decide (x.submitted = w.fam.nowMs / 1000) && p.recorder == a && bound w x.provider &&
  decide (p.activatedMs ≤ w.fam.nowMs) && env.appends w.fam

def opened (s : State) (a : AccountId) (x : Payload) (p : Policy) : State :=
  { s with
    disputes := upd s.disputes x.hash (some x.record)
    opened := upd s.opened x.hash (some ⟨a, p.digest, x.provider, x.kind, x.evidence, s.nowMs⟩)
    sequence := s.sequence + 1 }

/-- `RegisterCapacityDispute`. -/
def Register.exec (env : Env) (a : AccountId) (x : Payload) (c : Claim) : Prog State Unit := do
  requirePerm a filePerm
  require (x.claimOk c) .malformed
  let w ← view
  require (x.order.all w.fam.orders) .notFound
  require (w.fam.declared x.provider) .notFound
  match w.fam.disputes x.hash with
  | some d => do
    require (d.same x.record) .policy
    require (env.journal w.fam) .policy
    let o ← expect (openedFor w.fam x.hash d) .policy
    require (o.recordedBy == a) .unauthorized
  | none => do
    let p ← expect w.fam.policy .policy
    require (openOk env w a x p) .policy
    setFam (opened w.fam a x p)

structure Register.Common (a : AccountId) (x : Payload) (c : Claim) (w : World State) : Prop where
  permitted : w.authz.holds a filePerm = true
  claim : x.claimOk c = true
  order : (x.order.all w.fam.orders) = true
  declared : w.fam.declared x.provider = true

def Register.Replay (env : Env) (a : AccountId) (x : Payload) (s : State) : Prop :=
  ∃ d o, s.disputes x.hash = some d ∧ d.same x.record = true ∧ env.journal s = true ∧
    openedFor s x.hash d = some o ∧ o.recordedBy = a

theorem Register.exec_ok_iff (env : Env) (a : AccountId) (x : Payload) (c : Claim)
    (w w' : World State) :
    (Register.exec env a x c).run w = .ok ((), w') ↔ Register.Common a x c w ∧
      ((Register.Replay env a x w.fam ∧ w' = w) ∨
       (w.fam.disputes x.hash = none ∧ ∃ p, w.fam.policy = some p ∧ openOk env w a x p = true ∧
        w' = { w with fam := opened w.fam a x p })) := by
  cases hd : w.fam.disputes x.hash with
  | some d =>
    isi_ok [Register.exec, Register.Replay, hd]
    constructor
    · rintro ⟨h1, h2, h3, h4, h5, h6, o, h7, h8, h9⟩
      exact ⟨⟨h1, h2, h3, h4⟩, Or.inl ⟨⟨d, rfl, h5, h6, o, h7, h8⟩, h9⟩⟩
    · rintro ⟨⟨h1, h2, h3, h4⟩, ⟨⟨d', hd', h5, h6, o, h7, h8⟩, h9⟩ | ⟨h, _⟩⟩
      · cases hd'
        exact ⟨h1, h2, h3, h4, h5, h6, o, h7, h8, h9⟩
      · cases h
  | none =>
    isi_ok [Register.exec, Register.Replay, hd]
    constructor
    · rintro ⟨h1, h2, h3, h4, p, h5, h6, h7⟩
      exact ⟨⟨h1, h2, h3, h4⟩, Or.inr ⟨p, h5, h6, h7⟩⟩
    · rintro ⟨⟨h1, h2, h3, h4⟩, ⟨⟨d', hd', _⟩, _⟩ | ⟨p, h5, h6, h7⟩⟩
      · cases hd'
      · exact ⟨h1, h2, h3, h4, p, h5, h6, h7⟩

theorem Register.exec_within (env : Env) (a : AccountId) (x : Payload) (c : Claim) :
    (Register.exec env a x c).Within Effects.tables := by
  unfold Register.exec; effects

structure Decision where
  id : Nat
  expectedPolicy : Nat
  outcome : Nat
  decision : Nat
  rationale : Nat
  /-- The terminal entry is canonical. -/
  ok : Bool

/-- `resolved_dispute_replay_matches`. -/
def Terminal.matches (t : Terminal) (a : AccountId) (q : Decision) : Bool :=
  t.recordedBy == a && t.policy == q.expectedPolicy && t.outcome == q.outcome &&
  t.decision == q.decision && t.rationale == q.rationale

def resolveOk (env : Env) (w : World State) (a : AccountId) (q : Decision) (d : Dispute)
    (p : Policy) : Bool :=
  q.expectedPolicy == p.digest && p.recorder == a && q.ok && decide (p.activatedMs ≤ w.fam.nowMs) &&
  bound w d.provider && decide (w.fam.nowMs / 1000 ≠ 0) && env.appends w.fam

def resolved (s : State) (a : AccountId) (q : Decision) (d : Dispute) : State :=
  { s with
    disputes := upd s.disputes q.id
      (some { d with status := .resolved (s.nowMs / 1000) q.outcome q.rationale })
    terminal := upd s.terminal q.id
      (some ⟨a, q.expectedPolicy, q.outcome, s.nowMs, q.decision, q.rationale⟩)
    sequence := s.sequence + 1 }

/-- `ResolveSorafsCapacityDispute`. -/
def Resolve.exec (env : Env) (a : AccountId) (q : Decision) : Prog State Unit := do
  requirePerm a resolvePerm
  let w ← view
  require (env.journal w.fam) .policy
  require (decide (q.decision ≠ 0)) .malformed
  let d ← expect (w.fam.disputes q.id) .notFound
  let _ ← expect (openedFor w.fam q.id d) .policy
  if d.status = .pending then do
    let p ← expect w.fam.policy .policy
    require (resolveOk env w a q d p) .policy
    setFam (resolved w.fam a q d)
  else
    require ((w.fam.terminal q.id).any (fun t => t.matches a q)) .policy

structure Resolve.Common (env : Env) (a : AccountId) (q : Decision) (w : World State) (d : Dispute) :
    Prop where
  permitted : w.authz.holds a resolvePerm = true
  journal : env.journal w.fam = true
  decision : q.decision ≠ 0
  stored : w.fam.disputes q.id = some d
  opened : ∃ o, openedFor w.fam q.id d = some o

theorem Resolve.exec_ok_iff (env : Env) (a : AccountId) (q : Decision) (w w' : World State) :
    (Resolve.exec env a q).run w = .ok ((), w') ↔ ∃ d, Resolve.Common env a q w d ∧
      ((d.status = .pending ∧ ∃ p, w.fam.policy = some p ∧ resolveOk env w a q d p = true ∧
          w' = { w with fam := resolved w.fam a q d }) ∨
       (d.status ≠ .pending ∧ ((w.fam.terminal q.id).any fun t => t.matches a q) = true ∧ w' = w)) := by
  isi_ok [Resolve.exec, ite_ok_iff]
  constructor
  · rintro ⟨h1, h2, h3, d, h4, h5, h⟩
    exact ⟨d, ⟨h1, h2, h3, h4, h5⟩, h⟩
  · rintro ⟨d, ⟨h1, h2, h3, h4, h5⟩, h⟩
    exact ⟨h1, h2, h3, d, h4, h5, h⟩

theorem Resolve.exec_within (env : Env) (a : AccountId) (q : Decision) :
    (Resolve.exec env a q).Within Effects.tables := by
  unfold Resolve.exec; effects

end Iroha.Isi.SorafsPin.Dispute
