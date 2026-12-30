import Iroha.Isi.Soracloud.Training

/-! # `RetrySoracloudTrainingJob`, reachability and registration of the training family -/

namespace Iroha.Isi.Soracloud.Training

namespace Retry
structure Args where
  service : Nat
  job : Nat
  reasonBytes : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (j : Job) (d : Deployment) (n : Nat) : Job :=
  { j with version := d.version, retries := min (j.retries + 1) 255, status := .retryPending
           updated := n }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (x.reasonBytes ≤ 512)) .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (trainingBundle w.fam x.service) .policy
  let j ← expect (w.fam.models.jobs (x.service, x.job)) .notFound
  require (Checkpoint.openJob j) .policy
  require (decide (j.retries < j.maxRetries)) .policy
  require (row j d n).valid .malformed
  setFam (commitJob w.fam (row j d n) n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.reasonBytes ≤ 512 ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ d, trainingBundle w.fam x.service = some d ∧
    ∃ j, w.fam.models.jobs (x.service, x.job) = some j ∧ Checkpoint.openJob j = true ∧
    j.retries < j.maxRetries ∧ (row j d n).valid = true ∧
    w' = { w with fam := commitJob w.fam (row j d n) n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.1⟩

/-- Retries strictly increase up to their bound; progress and consumption are untouched. -/
theorem counted {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam)
    (hm : ∀ j, w.fam.models.jobs (x.service, x.job) = some j → j.maxRetries ≤ 16) :
    Good w'.fam ∧ w'.fam.seq = w.fam.seq + 1 ∧
    ∃ j j', w.fam.models.jobs (x.service, x.job) = some j ∧
      w'.fam.models.jobs (x.service, x.job) = some j' ∧ j'.retries = j.retries + 1 ∧
      j'.retries ≤ j'.maxRetries ∧ j'.completed = j.completed ∧ j'.computeUsed = j.computeUsed ∧
      j'.storageUsed = j.storageUsed := by
  obtain ⟨_, _, _, _, n, hn, d, _, j, hj, _, hr, hv, rfl⟩ := (ok ..).1 h
  have hk := (hg _ _ hj).1
  have hmax := hm j hj
  have e : min (j.retries + 1) 255 = j.retries + 1 := by omega
  refine ⟨commit_good hg hv, (State.next_eq hn).2, j, row j d n, hj, ?_, e, ?_, rfl, rfl, rfl⟩
  · rw [← hk]; exact upd_same _ _ _
  · show min (j.retries + 1) 255 ≤ j.maxRetries; omega
end Retry

/-- Every training command. -/
inductive Step : W → W → Prop
  | start {a x w w'} : (Start.exec a x).run w = .ok ((), w') → Step w w'
  | checkpoint {a x w w'} : (Checkpoint.exec a x).run w = .ok ((), w') → Step w w'
  | retry {a x w w'} : (Retry.exec a x).run w = .ok ((), w') → Step w w'

/-- Budgets, progress bounds and keys of all jobs, with the retry bound fixed at the start. -/
def Safe (s : State) : Prop := Good s ∧ ∀ k j, s.models.jobs k = some j → j.maxRetries ≤ 16 ∧
  j.retries ≤ j.maxRetries

theorem commit_safe {s : State} {j : Job} {n : Nat} (hs : Safe s) (hv : j.valid = true)
    (h1 : j.maxRetries ≤ 16) (h2 : j.retries ≤ j.maxRetries) : Safe (commitJob s j n) := by
  refine ⟨commit_good hs.1 hv, fun k q hq => ?_⟩
  by_cases e : k = (j.service, j.id)
  · have : j = q := by subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hq)
    exact this ▸ ⟨h1, h2⟩
  · exact hs.2 k q ((upd_other _ _ e).symm.trans hq)

theorem Step.safe {w w' : W} (h : Step w w') (hs : Safe w.fam) :
    Safe w'.fam ∧ w.fam.seq < w'.fam.seq := by
  cases h with
  | @start a x _ _ h =>
    obtain ⟨_, _, _, hb, u, _, _, n, hn, d, _, _, hv, rfl⟩ := (Start.ok ..).1 h
    simp only [Start.bounds, Bool.and_eq_true, decide_eq_true_eq] at hb
    refine ⟨commit_safe hs hv hb.1.1.1.2 (Nat.zero_le _), ?_⟩
    show _ < n; rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _
  | checkpoint h =>
    obtain ⟨_, _, _, _, _, n, hn, d, _, j, hj, _, _, q, _, cu, _, _, st, _, _, hv, rfl⟩ :=
      (Checkpoint.ok ..).1 h
    refine ⟨commit_safe hs hv (hs.2 _ _ hj).1 (hs.2 _ _ hj).2, ?_⟩
    show _ < n; rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _
  | retry h =>
    obtain ⟨_, _, _, _, n, hn, d, _, j, hj, _, hr, hv, rfl⟩ := (Retry.ok ..).1 h
    refine ⟨commit_safe hs hv (hs.2 _ _ hj).1 ?_, ?_⟩
    · show min (j.retries + 1) 255 ≤ j.maxRetries; omega
    · show _ < n; rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _

inductive Reach (w₀ : W) : W → Prop
  | refl : Reach w₀ w₀
  | step {w w'} : Reach w₀ w → Step w w' → Reach w₀ w'

theorem Reach.safe {w₀ w : W} (h : Reach w₀ w) (h₀ : Safe w₀.fam) : Safe w.fam := by
  induction h with
  | refl => exact h₀
  | step _ hs ih => exact (hs.safe ih).1

isi "soracloud::StartSoracloudTrainingJob" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::StartSoracloudTrainingJob {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_training_job_start_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_training_job(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_training_job_audit_event(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::impl SoraTrainingJobRecordV1 {"]
  model := Start.exec
  characterization := [Start.ok]
  effects := [Start.within]
  authority := [Start.authority]
  invariant := [Start.creates, Start.no_replay]

isi "soracloud::CheckpointSoracloudTrainingJob" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::CheckpointSoracloudTrainingJob {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_training_job_checkpoint_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_training_job("]
  model := Checkpoint.exec
  characterization := [Checkpoint.ok]
  effects := [Checkpoint.within]
  authority := [Checkpoint.authority]
  invariant := [Checkpoint.progress]

isi "soracloud::RetrySoracloudTrainingJob" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RetrySoracloudTrainingJob {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_training_job_retry_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn validate_training_reason("]
  model := Retry.exec
  characterization := [Retry.ok]
  effects := [Retry.within]
  authority := [Retry.authority]
  invariant := [Retry.counted]

end Iroha.Isi.Soracloud.Training
