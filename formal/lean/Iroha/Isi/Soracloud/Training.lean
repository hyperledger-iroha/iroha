import Iroha.Isi.Soracloud.State

/-!
# Training jobs

`StartSoracloudTrainingJob`, `CheckpointSoracloudTrainingJob` and `RetrySoracloudTrainingJob`.
-/

namespace Iroha.Isi.Soracloud.Training

/-- The active revision of a service that allows model training. -/
def trainingBundle (s : State) (service : Nat) : Option Deployment :=
  (s.deployment service).filter fun d =>
    match s.activeBundle d with
    | some b => b.training
    | none => false

/-- `SoraTrainingJobRecordV1::validate` (numeric part). -/
def _root_.Iroha.Isi.Soracloud.Job.valid (j : Job) : Bool :=
  decide (0 < j.workers ∧ 0 < j.target ∧ 0 < j.interval ∧ j.interval ≤ j.target ∧
    j.completed ≤ j.target ∧ 0 < j.stepUnits ∧ 0 < j.computeBudget ∧
    j.computeUsed ≤ j.computeBudget ∧ 0 < j.storageBudget ∧ j.storageUsed ≤ j.storageBudget ∧
    0 < j.created ∧ j.created ≤ j.updated) &&
  match j.lastCheckpoint with
  | some c => decide (0 < c ∧ c ≤ j.completed)
  | none => true

def jobEvent (j : Job) (n : Nat) : JobEvent := ⟨n, j.service, j.id, j.status, j.completed⟩

def commitJob (s : State) (j : Job) (n : Nat) : State :=
  { s with
    seq := n
    models := { s.models with
      jobs := upd s.models.jobs (j.service, j.id) (some j)
      jobEvents := jobEvent j n :: s.models.jobEvents } }

namespace Start
structure Args where
  service : Nat
  model : Nat
  job : Nat
  workers : Nat
  target : Nat
  interval : Nat
  maxRetries : Nat
  stepUnits : Nat
  computeBudget : Nat
  storageBudget : Nat
  signed : AccountId → Bool
  fmtOk : Bool

/-- The eight bounds checked in order. -/
def bounds (x : Args) : Bool :=
  decide (0 < x.workers ∧ x.workers ≤ 1024) && decide (0 < x.target) && decide (0 < x.interval) &&
  decide (x.interval ≤ x.target) && decide (x.maxRetries ≤ 16) && decide (0 < x.stepUnits) &&
  decide (0 < x.computeBudget) && decide (0 < x.storageBudget)

def row (x : Args) (d : Deployment) (n : Nat) : Job :=
  { service := x.service, version := d.version, model := x.model, id := x.job, status := .running
    workers := x.workers, target := x.target, completed := 0, interval := x.interval
    lastCheckpoint := none, checkpoints := 0, retries := 0, maxRetries := x.maxRetries
    stepUnits := x.stepUnits, computeBudget := x.computeBudget, computeUsed := 0
    storageBudget := x.storageBudget, storageUsed := 0, created := n, updated := n }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  require (bounds x) .malformed
  let w ← view
  let u ← expect (mulMax maxU64 x.stepUnits x.workers) .malformed
  require (decide (u ≤ x.computeBudget)) .malformed
  let n ← expect w.fam.next .policy
  let d ← expect (trainingBundle w.fam x.service) .policy
  expectNone (w.fam.models.jobs (x.service, x.job)) .alreadyExists
  require (row x d n).valid .malformed
  setFam (commitJob w.fam (row x d n) n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧ bounds x = true ∧
    ∃ u, mulMax maxU64 x.stepUnits x.workers = some u ∧ u ≤ x.computeBudget ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, trainingBundle w.fam x.service = some d ∧
    w.fam.models.jobs (x.service, x.job) = none ∧ (row x d n).valid = true ∧
    w' = { w with fam := commitJob w.fam (row x d n) n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

theorem creates {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.models.jobs (x.service, x.job) = none ∧ w'.fam.seq = w.fam.seq + 1 ∧
      ∃ j, w'.fam.models.jobs (x.service, x.job) = some j ∧ j.completed = 0 ∧ j.computeUsed = 0 ∧
        j.status = .running ∧ j.valid = true := by
  obtain ⟨_, _, _, _, u, _, _, n, hn, d, _, hf, hv, rfl⟩ := (ok ..).1 h
  exact ⟨hf, (State.next_eq hn).2, row x d n, upd_same _ _ _, rfl, rfl, rfl, hv⟩

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e1 : y.service = x.service) (e2 : y.job = x.job) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, j, hj, _⟩ := creates h
  have := (creates h2).1
  rw [e1, e2, hj] at this; cases this
end Start

/-- Jobs are stored under their own key and satisfy their record rules. -/
def Good (s : State) : Prop :=
  ∀ k j, s.models.jobs k = some j → (j.service, j.id) = k ∧ j.valid = true

theorem commit_good {s : State} {j : Job} {n : Nat} (hg : Good s) (hv : j.valid = true) :
    Good (commitJob s j n) := by
  intro k q hq
  by_cases e : k = (j.service, j.id)
  · have : j = q := by subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hq)
    exact this ▸ ⟨e.symm, hv⟩
  · exact hg k q ((upd_other _ _ e).symm.trans hq)

namespace Checkpoint
structure Args where
  service : Nat
  job : Nat
  step : Nat
  size : Nat
  signed : AccountId → Bool
  fmtOk : Bool

/-- Alignment with the checkpoint interval, or the final step. -/
def stepOk (x : Args) (j : Job) : Bool :=
  decide (j.completed < x.step) && decide (x.step ≤ j.target) &&
  (x.step == j.target || x.step % j.interval == 0)

/-- `delta · step_compute_units · worker_group_size`, checked. -/
def cost (x : Args) (j : Job) : Option Nat := do
  let a ← mulMax maxU64 (x.step - j.completed) j.stepUnits
  mulMax maxU64 a j.workers

def row (j : Job) (x : Args) (d : Deployment) (compute storage n : Nat) : Job :=
  { j with version := d.version, computeUsed := compute, storageUsed := storage
           completed := x.step, checkpoints := min (j.checkpoints + 1) maxU32
           lastCheckpoint := some x.step
           status := if j.target ≤ x.step then .completed else .running, updated := n }

def openJob (j : Job) : Bool := j.status != .completed && j.status != .exhausted

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  require (decide (0 < x.step) && decide (0 < x.size)) .malformed
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (trainingBundle w.fam x.service) .policy
  let j ← expect (w.fam.models.jobs (x.service, x.job)) .notFound
  require (openJob j) .policy
  require (stepOk x j) .policy
  let q ← expect (cost x j) .arithmetic
  let cu ← expect (addMax maxU64 j.computeUsed q) .arithmetic
  require (decide (cu ≤ j.computeBudget)) .policy
  let st ← expect (addMax maxU64 j.storageUsed x.size) .arithmetic
  require (decide (st ≤ j.storageBudget)) .policy
  require (row j x d cu st n).valid .malformed
  setFam (commitJob w.fam (row j x d cu st n) n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧ 0 < x.step ∧ 0 < x.size ∧
  ∃ n, w.fam.next = some n ∧ ∃ d, trainingBundle w.fam x.service = some d ∧
  ∃ j, w.fam.models.jobs (x.service, x.job) = some j ∧ openJob j = true ∧ stepOk x j = true ∧
  ∃ q, cost x j = some q ∧ ∃ cu, addMax maxU64 j.computeUsed q = some cu ∧ cu ≤ j.computeBudget ∧
  ∃ st, addMax maxU64 j.storageUsed x.size = some st ∧ st ≤ j.storageBudget ∧
  (row j x d cu st n).valid = true ∧
  w' = { w with fam := commitJob w.fam (row j x d cu st n) n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

/-- Progress strictly increases, the charged compute is the exact step cost and both budgets hold. -/
theorem progress {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam) :
    Good w'.fam ∧ w'.fam.seq = w.fam.seq + 1 ∧
    ∃ j j', w.fam.models.jobs (x.service, x.job) = some j ∧
      w'.fam.models.jobs (x.service, x.job) = some j' ∧ j.completed < j'.completed ∧
      j'.completed ≤ j'.target ∧ j'.target = j.target ∧
      j'.computeUsed = j.computeUsed + (x.step - j.completed) * j.stepUnits * j.workers ∧
      j'.computeUsed ≤ j'.computeBudget ∧ j'.storageUsed = j.storageUsed + x.size ∧
      j'.storageUsed ≤ j'.storageBudget ∧
      (j'.status = .completed ↔ j'.completed = j'.target) := by
  obtain ⟨_, _, _, _, _, n, hn, d, _, j, hj, _, hs, q, hq, cu, hcu, hc, st, hst, hb, hv, rfl⟩ :=
    (ok ..).1 h
  simp only [stepOk, Bool.and_eq_true, decide_eq_true_eq] at hs
  have hk := (hg _ _ hj).1
  simp only [cost, Option.bind_eq_bind, Option.bind_eq_some_iff] at hq
  obtain ⟨m, hm, hq⟩ := hq
  have hm := (mulMax_eq_some.1 hm).2
  have hq := (mulMax_eq_some.1 hq).2
  have hcu := (addMax_eq_some.1 hcu).2
  refine ⟨commit_good hg hv, (State.next_eq hn).2, j, row j x d cu st n, hj, ?_, hs.1.1, hs.1.2, rfl,
    ?_, hc, (addMax_eq_some.1 hst).2, hb, ?_⟩
  · rw [← hk]; exact upd_same _ _ _
  · show cu = _; rw [hcu, hq, hm]
  · show (if j.target ≤ x.step then JobStatus.completed else .running) = .completed ↔ x.step = j.target
    by_cases hle : j.target ≤ x.step
    · rw [if_pos hle]; exact ⟨fun _ => Nat.le_antisymm hs.1.2 hle, fun _ => rfl⟩
    · rw [if_neg hle]; exact ⟨(fun e => by cases e), fun e => absurd (Nat.le_of_eq e.symm) hle⟩
end Checkpoint

end Iroha.Isi.Soracloud.Training
