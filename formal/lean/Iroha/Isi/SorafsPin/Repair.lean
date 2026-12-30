import Iroha.Isi.SorafsPin.Common

/-!
# Repair ledger

`SubmitSorafsRepairTask`, `ApplySorafsRepairTaskAction` and `SubmitSorafsRepairAppeal`. Payload
decoding, digests and the final record validation are opaque facts; leases, generations, revisions,
receipts, time order, terminal outcomes, permissions and every status counter are concrete. The
repair event journal is its length plus the opaque integrity checks of `emit_repair_ledger_event`.
-/

namespace Iroha.Isi.SorafsPin.Repair

structure Lease where
  owner : AccountId
  gen : Nat
  acquired : Nat
  renewed : Nat
  expires : Nat
  deriving DecidableEq

inductive Kind where
  | completed (evidence : Nat)
  | failed (digest : Nat)
  | escalated (proposal : Nat)
  deriving DecidableEq

structure Terminal where
  kind : Kind
  gen : Nat
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq

structure Slash where
  digest : Nat
  by_ : AccountId
  at_ : Nat
  deriving DecidableEq

structure Appeal where
  slash : Nat
  appellant : AccountId
  evidence : Nat
  reason : Nat
  at_ : Nat
  deriving DecidableEq

/-- A decoded repair report; `payload` identifies its exact bytes. -/
structure Report where
  payload : Nat
  ticket : Nat
  auditor : AccountId
  provider : Nat
  manifest : Nat
  submitted : Nat
  ok : Bool
  deriving DecidableEq

structure Receipt where
  key : Nat
  digest : Nat
  rev : Nat
  deriving DecidableEq

structure Task where
  source : Nat
  report : Report
  submittedBy : AccountId
  submittedAt : Nat
  rev : Nat
  lease : Option Lease
  terminal : Option Terminal
  slash : Option Slash
  appeal : Option Appeal
  receipts : List Receipt
  updated : Nat
  deriving DecidableEq

structure Status where
  tasks : Nat := 0
  leased : Nat := 0
  terminal : Nat := 0
  completed : Nat := 0
  failed : Nat := 0
  escalated : Nat := 0
  slashes : Nat := 0
  appeals : Nat := 0
  updated : Nat := 0

structure State where
  nowMs : Nat
  genesis : Bool
  tasks : Table Nat Task
  /-- Source identity to its ticket and report bytes. -/
  sources : Nat → Option (Nat × Nat)
  status : Option Status
  journal : Nat
  owners : Nat → Option AccountId

structure Env where
  /-- `validate_repair_task_record`. -/
  record : Task → Bool
  /-- `emit_repair_ledger_event` accepts the next event. -/
  appends : State → Bool

def maxReceipts : Nat := 64
def worker (provider : Nat) : Perm := ⟨"CanOperateSorafsRepair", [provider]⟩

def inc (n : Nat) : Option Nat := if n + 1 ≤ u64Max then some (n + 1) else none

def newTask (s : State) (a : AccountId) (source : Nat) (r : Report) : Task :=
  ⟨source, r, a, s.nowMs, 1, none, none, none, none, [], s.nowMs⟩

/-- The next ledger status of a new task. -/
def submitStatus (s : State) : Option Status :=
  let st := s.status.getD {}
  if st.updated ≠ 0 ∧ s.nowMs < st.updated then none
  else (inc st.tasks).map (fun n => { st with tasks := n, updated := s.nowMs })

def submitted (s : State) (a : AccountId) (source : Nat) (r : Report) (st : Status) : State :=
  { s with
    tasks := s.tasks.put r.ticket (newTask s a source r)
    sources := fun x => if x = source then some (r.ticket, r.payload) else s.sources x
    status := some st
    journal := s.journal + 1 }

/-- `SubmitSorafsRepairTask`. -/
def Submit.exec (env : Env) (a : AccountId) (source : Nat) (r : Report) : Prog State Unit := do
  require (decide (source ≠ 0)) .malformed
  let w ← view
  require (w.ledger.account a) .notFound
  require r.ok .malformed
  require (r.auditor == a) .unauthorized
  require (w.fam.genesis || w.authz.holds a (worker r.provider)) .unauthorized
  require (decide (w.fam.nowMs ≠ 0)) .policy
  require (decide (r.submitted ≤ w.fam.nowMs / 1000)) .policy
  match w.fam.sources source with
  | some b => do
    let t ← expect (w.fam.tasks.get b.1) .policy
    require (b.2 == r.payload && t.source == source && t.report.payload == r.payload) .policy
  | none => do
    expectNone (w.fam.tasks.get r.ticket) .alreadyExists
    require (env.record (newTask w.fam a source r)) .malformed
    let st ← expect (submitStatus w.fam) .policy
    require (env.appends w.fam) .policy
    setFam (submitted w.fam a source r st)

structure Submit.Common (a : AccountId) (source : Nat) (r : Report) (w : World State) : Prop where
  source : source ≠ 0
  account : w.ledger.account a = true
  report : r.ok = true
  auditor : r.auditor = a
  permitted : w.fam.genesis = true ∨ w.authz.holds a (worker r.provider) = true
  time : w.fam.nowMs ≠ 0
  before : r.submitted ≤ w.fam.nowMs / 1000

def Submit.Replay (source : Nat) (r : Report) (s : State) : Prop :=
  ∃ b t, s.sources source = some b ∧ s.tasks.get b.1 = some t ∧ b.2 = r.payload ∧
    t.source = source ∧ t.report.payload = r.payload

structure Submit.Fresh (env : Env) (a : AccountId) (source : Nat) (r : Report) (s : State)
    (st : Status) : Prop where
  unbound : s.sources source = none
  ticket : s.tasks.get r.ticket = none
  record : env.record (newTask s a source r) = true
  status : submitStatus s = some st
  appends : env.appends s = true

theorem Submit.exec_ok_iff (env : Env) (a : AccountId) (source : Nat) (r : Report)
    (w w' : World State) :
    (Submit.exec env a source r).run w = .ok ((), w') ↔ Submit.Common a source r w ∧
      ((Submit.Replay source r w.fam ∧ w' = w) ∨
       (∃ st, Submit.Fresh env a source r w.fam st ∧
        w' = { w with fam := submitted w.fam a source r st })) := by
  cases hb : w.fam.sources source with
  | some b =>
    isi_ok [Submit.exec, hb]
    constructor
    · rintro ⟨h1, h2, h3, h4, h5, h6, h7, t, h8, h9, h10, h11, h⟩
      exact ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, Or.inl ⟨⟨b, t, hb, h8, h9, h10, h11⟩, h⟩⟩
    · rintro ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, ⟨⟨b', t, hb', h8, h9, h10, h11⟩, h⟩ | ⟨st, f, _⟩⟩
      · rw [hb] at hb'; cases hb'
        exact ⟨h1, h2, h3, h4, h5, h6, h7, t, h8, h9, h10, h11, h⟩
      · have := f.unbound; rw [hb] at this; cases this
  | none =>
    isi_ok [Submit.exec, hb]
    constructor
    · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, st, h10, h11, h⟩
      exact ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, Or.inr ⟨st, ⟨hb, h8, h9, h10, h11⟩, h⟩⟩
    · rintro ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, ⟨⟨b', t, hb', _⟩, _⟩ | ⟨st, f, h⟩⟩
      · rw [hb] at hb'; cases hb'
      · exact ⟨h1, h2, h3, h4, h5, h6, h7, f.ticket, f.record, st, f.status, f.appends, h⟩

theorem Submit.exec_within (env : Env) (a : AccountId) (source : Nat) (r : Report) :
    (Submit.exec env a source r).Within Effects.tables := by
  unfold Submit.exec; effects

end Iroha.Isi.SorafsPin.Repair
