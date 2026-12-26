import Iroha.Isi.SorafsPin.RepairAct

/-!
# Repair appeals and what one action does to a task
-/

namespace Iroha.Isi.SorafsPin.Repair

def Kind.isEscalated : Kind → Bool
  | .escalated _ => true
  | _ => false

structure Reason where
  id : Nat
  ok : Bool

/-- The complete effect of one appeal. -/
def appeal (env : Env) (s : State) (a : AccountId) (q : Request) (t : Task) (evidence : Nat)
    (reason : Reason) : Option (Task × Status) :=
  match t.slash, t.terminal, s.status with
  | some sl, some term, some st =>
    if q.expectedRev = t.rev ∧ s.owners t.report.provider = some a ∧ t.appeal = none ∧
        term.kind.isEscalated = true ∧ sl.at_ ≤ s.nowMs ∧ t.updated ≤ s.nowMs ∧ st.updated ≤ s.nowMs then
      (receipt { t with appeal := some ⟨sl.digest, a, evidence, reason.id, s.nowMs⟩ } q s.nowMs).bind
        (fun t' => (inc st.appeals).bind (fun n =>
          if env.record t' && env.appends s then
            some (t', { st with appeals := n, updated := s.nowMs }) else none))
    else none
  | _, _, _ => none

/-- `SubmitSorafsRepairAppeal`. -/
def Appeal.exec (env : Env) (a : AccountId) (q : Request) (evidence : Nat) (reason : Reason) :
    Prog State Unit := do
  require (q.ok && reason.ok && decide (evidence ≠ 0)) .malformed
  let w ← view
  require (decide (w.fam.nowMs ≠ 0)) .policy
  let t ← expect (w.fam.tasks.get q.ticket) .notFound
  match used t q.key with
  | some d => require (d == q.digest) .policy
  | none => do
    let y ← expect (appeal env w.fam a q t evidence reason) .policy
    setFam (acted w.fam q y)

theorem Appeal.exec_ok_iff (env : Env) (a : AccountId) (q : Request) (evidence : Nat) (reason : Reason)
    (w w' : World State) :
    (Appeal.exec env a q evidence reason).run w = .ok ((), w') ↔
      (q.ok = true ∧ reason.ok = true ∧ evidence ≠ 0) ∧ w.fam.nowMs ≠ 0 ∧
      ∃ t, w.fam.tasks.get q.ticket = some t ∧
        ((used t q.key = some q.digest ∧ w' = w) ∨
         (used t q.key = none ∧ ∃ y, appeal env w.fam a q t evidence reason = some y ∧
          w' = { w with fam := acted w.fam q y })) := by
  isi_ok [Appeal.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    and_congr_right fun _ => exists_congr fun t => and_congr_right fun _ => ?_
  cases used t q.key with
  | some d => isi_ok [Option.some.injEq]; simp
  | none => isi_ok [Option.some.injEq]; simp

theorem Appeal.exec_within (env : Env) (a : AccountId) (q : Request) (evidence : Nat) (reason : Reason) :
    (Appeal.exec env a q evidence reason).Within Effects.tables := by
  unfold Appeal.exec; effects

/-! ## Task facts -/

def leaseW (t : Task) : Nat := if t.lease.isSome then 1 else 0
def termW (t : Task) : Nat := if t.terminal.isSome then 1 else 0
def complW (t : Task) : Nat := match t.terminal with | some ⟨.completed _, _, _, _⟩ => 1 | _ => 0
def failW (t : Task) : Nat := match t.terminal with | some ⟨.failed _, _, _, _⟩ => 1 | _ => 0
def escW (t : Task) : Nat := match t.terminal with | some ⟨.escalated _, _, _, _⟩ => 1 | _ => 0
def slashW (t : Task) : Nat := if t.slash.isSome then 1 else 0
def appealW (t : Task) : Nat := if t.appeal.isSome then 1 else 0

/-- The task's own lifecycle. -/
structure TaskOk (t : Task) : Prop where
  rev : t.rev = t.receipts.length + 1
  bound : t.receipts.length ≤ maxReceipts
  exclusive : t.terminal.isSome = true → t.lease = none
  slash : t.slash.isSome = true ↔ ∃ k, t.terminal = some k ∧ k.kind.isEscalated = true
  appeal : t.appeal.isSome = true → t.slash.isSome = true

/-- Both ledgers of one change agree. -/
structure Counted (t : Task) (st : Status) (t' : Task) (st' : Status) : Prop where
  tasks : st'.tasks = st.tasks
  leased : st'.leased + leaseW t = st.leased + leaseW t'
  terminal : st'.terminal + termW t = st.terminal + termW t'
  completed : st'.completed + complW t = st.completed + complW t'
  failed : st'.failed + failW t = st.failed + failW t'
  escalated : st'.escalated + escW t = st.escalated + escW t'
  slashes : st'.slashes + slashW t = st.slashes + slashW t'
  appeals : st'.appeals + appealW t = st.appeals + appealW t'

theorem inc_some {n m : Nat} (h : inc n = some m) : m = n + 1 := by
  unfold inc at h; split at h <;> simp at h; exact h.symm

theorem close_some {st st' : Status} (h : st.close = some st') :
    st' = { st with leased := st.leased - 1, terminal := st.terminal + 1 } ∧ st.leased ≠ 0 := by
  unfold Status.close at h
  split at h
  · cases h
  · simp only [Option.map_eq_some_iff] at h
    obtain ⟨n, hn, rfl⟩ := h
    rw [inc_some hn]; exact ⟨rfl, by assumption⟩

theorem holds_some {t : Task} {a : AccountId} {g now : Nat} (h : holds t a g now = true) :
    ∃ l, t.lease = some l ∧ l.owner = a ∧ l.gen = g ∧ now < l.expires := by
  unfold holds at h
  rw [Option.any_eq_true] at h
  obtain ⟨l, hl, h⟩ := h
  simp only [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
  exact ⟨l, hl, h.1.1.1, h.1.2, h.2⟩

/-- What an action on a live task leaves unchanged, and its lifecycle effect. -/
structure Performed (a : AccountId) (now : Nat) (t t' : Task) : Prop where
  source : t'.source = t.source
  report : t'.report = t.report
  rev : t'.rev = t.rev
  receipts : t'.receipts = t.receipts
  appeal : t'.appeal = t.appeal
  exclusive : t'.terminal.isSome = true → t'.lease = none
  slash : t'.slash.isSome = true ↔ ∃ k, t'.terminal = some k ∧ k.kind.isEscalated = true
  /-- A terminal outcome is written only by the holder of an unexpired lease. -/
  owner : ∀ k, t'.terminal = some k → k.by_ = a ∧ ∃ l, t.lease = some l ∧ l.owner = a ∧
    l.gen = k.gen ∧ now < l.expires

end Iroha.Isi.SorafsPin.Repair
