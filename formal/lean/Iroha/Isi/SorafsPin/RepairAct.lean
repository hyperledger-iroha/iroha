import Iroha.Isi.SorafsPin.Repair

/-!
# Repair task actions
-/

namespace Iroha.Isi.SorafsPin.Repair

structure Request where
  ticket : Nat
  /-- The ticket identifier and idempotency key are canonical. -/
  ok : Bool
  key : Nat
  /-- Digest over the authority and the exact instruction. -/
  digest : Nat
  expectedRev : Nat

/-- A decoded slash proposal. -/
structure Proposal where
  digest : Nat
  ticket : Nat
  provider : Nat
  manifest : Nat
  auditor : AccountId
  approval : Bool
  submitted : Nat
  ok : Bool

inductive Action where
  | claim (duration : Nat)
  | renew (gen duration : Nat)
  | complete (gen evidence : Nat)
  | fail (gen digest : Nat)
  | escalate (gen : Nat) (p : Proposal)

/-- `repair_action_is_replay`: a used key answers replay or conflict. -/
def used (t : Task) (key : Nat) : Option Nat := (t.receipts.find? (fun r => r.key == key)).map Receipt.digest

def durationOk (d : Nat) : Bool := decide (1000 ≤ d) && decide (d ≤ 86400000)

/-- `ensure_repair_receipt_capacity`. -/
def room (t : Task) (after : Nat) : Bool := decide (t.receipts.length + 1 + after ≤ maxReceipts)

/-- `repair_active_lease`. -/
def holds (t : Task) (a : AccountId) (gen now : Nat) : Bool :=
  t.lease.any (fun l => l.owner == a && decide (gen ≠ 0) && l.gen == gen && decide (now < l.expires))

def terminalTask (t : Task) (k : Kind) (gen : Nat) (a : AccountId) (now : Nat) : Task :=
  { t with terminal := some ⟨k, gen, a, now⟩, lease := none }

/-- Counters of a terminal outcome. -/
def Status.close (st : Status) : Option Status :=
  if st.leased = 0 then none else
  (inc st.terminal).map (fun n => { st with leased := st.leased - 1, terminal := n })

def proposalOk (t : Task) (p : Proposal) (now : Nat) : Bool :=
  p.ok && p.ticket == t.report.ticket && p.provider == t.report.provider &&
  p.manifest == t.report.manifest && p.auditor == t.report.auditor && !p.approval &&
  decide (t.report.submitted ≤ p.submitted) && decide (p.submitted ≤ now / 1000)

/-- One action on a live task. `permitted` is the current worker permission. -/
def perform (now : Nat) (permitted : AccountId → Bool) (a : AccountId) (t : Task) (st : Status) :
    Action → Option (Task × Status)
  | .claim d =>
    if room t 2 && durationOk d && decide (now + d ≤ u64Max) then
      match t.lease with
      | some l =>
        if now < l.expires ∧ permitted l.owner = true then none else
        if l.gen + 1 ≤ u64Max then
          some ({ t with lease := some ⟨a, l.gen + 1, now, now, now + d⟩ }, st) else none
      | none => (inc st.leased).map (fun n =>
          ({ t with lease := some ⟨a, 1, now, now, now + d⟩ }, { st with leased := n }))
    else none
  | .renew g d =>
    if room t 2 && durationOk d && holds t a g now && decide (now + d ≤ u64Max) then
      t.lease.map (fun l => ({ t with lease := some { l with renewed := now, expires := now + d } }, st))
    else none
  | .complete g e =>
    if room t 0 && decide (e ≠ 0) && holds t a g now then
      st.close.bind (fun st => (inc st.completed).map (fun n =>
        (terminalTask t (.completed e) g a now, { st with completed := n })))
    else none
  | .fail g e =>
    if room t 0 && decide (e ≠ 0) && holds t a g now then
      st.close.bind (fun st => (inc st.failed).map (fun n =>
        (terminalTask t (.failed e) g a now, { st with failed := n })))
    else none
  | .escalate g p =>
    if room t 1 && holds t a g now && proposalOk t p now then
      st.close.bind (fun st => (inc st.escalated).bind (fun n => (inc st.slashes).map (fun m =>
        ({ terminalTask t (.escalated p.digest) g a now with slash := some ⟨p.digest, a, now⟩ },
          { st with escalated := n, slashes := m }))))
    else none

/-- `append_repair_receipt`. -/
def receipt (t : Task) (q : Request) (now : Nat) : Option Task :=
  if t.receipts.length < maxReceipts ∧ t.rev + 1 ≤ u64Max then
    some { t with receipts := t.receipts ++ [⟨q.key, q.digest, t.rev + 1⟩], rev := t.rev + 1, updated := now }
  else none

/-- The complete effect of one action on a task and its ledger status. -/
def act (env : Env) (w : World State) (a : AccountId) (q : Request) (t : Task) (x : Action) :
    Option (Task × Status) :=
  if w.authz.holds a (worker t.report.provider) = true ∧ q.expectedRev = t.rev ∧ t.terminal = none ∧
      t.updated ≤ w.fam.nowMs then
    w.fam.status.bind (fun st =>
      if st.updated ≤ w.fam.nowMs then
        (perform w.fam.nowMs (fun b => w.authz.holds b (worker t.report.provider)) a t st x).bind (fun y =>
          (receipt y.1 q w.fam.nowMs).bind (fun t' =>
            if env.record t' && env.appends w.fam then some (t', { y.2 with updated := w.fam.nowMs })
            else none))
      else none)
  else none

def acted (s : State) (q : Request) (x : Task × Status) : State :=
  { s with tasks := s.tasks.put q.ticket x.1, status := some x.2, journal := s.journal + 1 }

/-- `ApplySorafsRepairTaskAction`. -/
def Act.exec (env : Env) (x : Action) (a : AccountId) (q : Request) : Prog State Unit := do
  require q.ok .malformed
  let w ← view
  require (decide (w.fam.nowMs ≠ 0)) .policy
  let t ← expect (w.fam.tasks.get q.ticket) .notFound
  match used t q.key with
  | some d => require (d == q.digest) .policy
  | none => do
    let y ← expect (act env w a q t x) .policy
    setFam (acted w.fam q y)

theorem Act.exec_ok_iff (env : Env) (x : Action) (a : AccountId) (q : Request) (w w' : World State) :
    (Act.exec env x a q).run w = .ok ((), w') ↔ q.ok = true ∧ w.fam.nowMs ≠ 0 ∧
      ∃ t, w.fam.tasks.get q.ticket = some t ∧
        ((used t q.key = some q.digest ∧ w' = w) ∨
         (used t q.key = none ∧ ∃ y, act env w a q t x = some y ∧
          w' = { w with fam := acted w.fam q y })) := by
  isi_ok [Act.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => exists_congr fun t => and_congr_right fun _ => ?_
  cases used t q.key with
  | some d => isi_ok [Option.some.injEq]; simp
  | none => isi_ok [Option.some.injEq]; simp

theorem Act.exec_within (env : Env) (x : Action) (a : AccountId) (q : Request) :
    (Act.exec env x a q).Within Effects.tables := by
  unfold Act.exec; effects

end Iroha.Isi.SorafsPin.Repair
