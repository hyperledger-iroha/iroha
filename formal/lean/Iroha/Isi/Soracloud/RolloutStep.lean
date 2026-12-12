import Iroha.Isi.Soracloud.Rollback

/-! # `AdvanceSoracloudRollout` -/

namespace Iroha.Isi.Soracloud.Advance

structure Args where
  service : Nat
  /-- Creation sequence named by the rollout handle. -/
  handle : Nat
  healthy : Bool
  promote : Option Nat
  signed : AccountId → Bool
  fmtOk : Bool

/-- A healthy step. -/
def promoteTo (r : Rollout) (p n : Nat) : Rollout :=
  { r with traffic := p, stage := if p = 100 then .promoted else .canary, failures := 0, updated := n }

/-- An unhealthy step, before the threshold is examined. -/
def failOnce (r : Rollout) (n : Nat) : Rollout :=
  { r with failures := min (r.failures + 1) maxU32, updated := n }

def rolledBackRow (d : Deployment) (b : Bundle) (r : Rollout) (n p : Nat) (l : Option Lease)
    (v : List VolumeState) : Deployment :=
  { d with
    version := r.baseline, serviceHash := b.serviceHash, containerHash := b.containerHash
    process := p, processSeq := n, active := none
    last := some { failOnce r n with stage := .rolledBack, traffic := 0 }, lease := l, volumes := v }

/-- The next deployment row and the audit action; `none` refuses. -/
def next (s : State) (x : Args) (d : Deployment) (r : Rollout) (n : Nat) :
    Option (Deployment × ServiceAction) :=
  match x.promote with
  | some p =>
    if p < r.traffic ∨ p < r.canary then none
    else some ({ d with
      active := if p = 100 then none else some (promoteTo r p n)
      last := some (promoteTo r p n) }, .rollout)
  | none =>
    if (failOnce r n).failures < r.maxFailures then
      some ({ d with active := some (failOnce r n), last := some (failOnce r n) }, .rollout)
    else do
      let b ← s.svc.revisions d.service r.baseline
      let l ← buildLease b (some d) s.env.height false
      let v ← buildVolumes b l (some d)
      let p ← Upgrade.nextProcess d.process
      return (rolledBackRow d b r n p l v, .rollback)

def event (d' : Deployment) (action : ServiceAction) (old n height : Nat) : ServiceEvent :=
  { d'.event action n height with fromVersion := some old, rollout := d'.last }

def targetAllowed (manager : Bool) (cur b : Bundle) (q : Deployment × ServiceAction) : Bool :=
  (if q.2 = .rollback then Upgrade.termsAllowed manager cur b else true) && q.1.matches b

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (serviceOp w a x.service .release) .unauthorized
  require (x.signed a) .verification
  require (x.fmtOk && decide ((x.promote.getD 0) ≤ 100)) .malformed
  require (x.healthy == x.promote.isSome) .malformed
  let d ← expect (w.fam.deployment x.service) .notFound
  let cur ← expect (w.fam.activeBundle d) .notFound
  require (cur.runtime != .inrou) .policy
  let r ← expect d.active .notFound
  require (r.created == x.handle) .policy
  let n ← expect w.fam.next .policy
  let q ← expect (next w.fam x d r n) .policy
  let b ← expect (w.fam.svc.revisions q.1.service q.1.version) .notFound
  require (targetAllowed (w.authz.holds a manage) cur b q) .malformed
  require (event q.1 q.2 d.version n w.fam.env.height).valid .malformed
  setFam (w.fam.commitService q.1 (event q.1 q.2 d.version n w.fam.env.height))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .release = true ∧ x.signed a = true ∧ x.fmtOk = true ∧ x.promote.getD 0 ≤ 100 ∧
  x.healthy = x.promote.isSome ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ cur, w.fam.activeBundle d = some cur ∧ (cur.runtime != .inrou) = true ∧
  ∃ r, d.active = some r ∧ r.created = x.handle ∧ ∃ n, w.fam.next = some n ∧
  ∃ q, next w.fam x d r n = some q ∧ ∃ b, w.fam.svc.revisions q.1.service q.1.version = some b ∧
  targetAllowed (w.authz.holds a manage) cur b q = true ∧
  (event q.1 q.2 d.version n w.fam.env.height).valid = true ∧
  w' = { w with fam := w.fam.commitService q.1 (event q.1 q.2 d.version n w.fam.env.height) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]

theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .release = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- What one accepted step does to the rollout: the identity never changes, a healthy step never
lowers traffic, an unhealthy one counts a failure or rolls back to the recorded baseline. -/
theorem next_spec {s : State} {x : Args} {d : Deployment} {r : Rollout} {n : Nat}
    {q : Deployment × ServiceAction} (h : next s x d r n = some q) :
    q.1.service = d.service ∧ q.1.configGen = d.configGen ∧ q.1.revisions = d.revisions ∧
    ∃ r', q.1.last = some r' ∧ r'.created = r.created ∧ r'.baseline = r.baseline ∧
      r'.candidate = r.candidate ∧ r'.updated = n ∧
      ((q.2 = .rollout ∧ q.1.version = d.version ∧ q.1.process = d.process ∧ r.traffic ≤ r'.traffic ∧
          (q.1.active = none ∨ q.1.active = some r')) ∨
       (q.2 = .rollback ∧ q.1.version = r.baseline ∧ q.1.process = d.process + 1 ∧
          r'.traffic = 0 ∧ r'.stage = .rolledBack ∧ q.1.active = none ∧
          r.maxFailures ≤ r'.failures)) := by
  unfold next at h
  split at h
  · rename_i p hp
    split at h
    · cases h
    · rename_i hge
      simp only [Option.some.injEq] at h
      subst h
      refine ⟨rfl, rfl, rfl, promoteTo r p n, rfl, rfl, rfl, rfl, rfl, Or.inl ⟨rfl, rfl, rfl, ?_, ?_⟩⟩
      · simp only [not_or, Nat.not_lt] at hge; exact hge.1
      · by_cases h100 : p = 100
        · exact Or.inl (if_pos h100)
        · exact Or.inr (if_neg h100)
  · split at h
    · simp only [Option.some.injEq] at h
      subst h
      exact ⟨rfl, rfl, rfl, failOnce r n, rfl, rfl, rfl, rfl, rfl,
        Or.inl ⟨rfl, rfl, rfl, Nat.le_refl _, Or.inr rfl⟩⟩
    · rename_i hf
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def,
        Option.some.injEq] at h
      obtain ⟨b, _, l, _, v, _, p, hp, rfl⟩ := h
      exact ⟨rfl, rfl, rfl, { failOnce r n with stage := .rolledBack, traffic := 0 }, rfl, rfl, rfl,
        rfl, rfl, Or.inr ⟨rfl, rfl, (Upgrade.nextProcess_eq hp).2, rfl, rfl, rfl, Nat.not_lt.1 hf⟩⟩

/-- The rollout state machine is monotone. -/
theorem monotone {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d r d' r', w.fam.deployment x.service = some d ∧ d.active = some r ∧ r.created = x.handle ∧
      w'.fam.deployment x.service = some d' ∧ d'.last = some r' ∧ r'.created = r.created ∧
      w'.fam.seq = w.fam.seq + 1 ∧ d.process ≤ d'.process ∧
      ((d'.version = d.version ∧ r.traffic ≤ r'.traffic ∧ (d'.active = none ∨ d'.active = some r')) ∨
        (d'.version = r.baseline ∧ r'.stage = .rolledBack ∧ d'.active = none ∧
          r.maxFailures ≤ r'.failures)) := by
  obtain ⟨_, _, _, _, _, d, hd, _, _, _, r, hr, hh, n, hn, q, hq, b, _, _, _, rfl⟩ := (ok ..).1 h
  obtain ⟨e1, _, _, r', h1, h2, _, _, _, hcase⟩ := next_spec hq
  refine ⟨d, r, q.1, r', hd, hr, hh, ?_, h1, h2, (State.next_eq hn).2, ?_, ?_⟩
  · exact (deployment_commit _ _ _ _).trans (if_pos (e1.trans (Rollback.find_service hd)))
  · rcases hcase with ⟨_, _, hp, _⟩ | ⟨_, _, hp, _⟩ <;> rw [hp]
    · exact Nat.le_refl _
    · exact Nat.le_succ _
  · rcases hcase with ⟨_, hv, _, ht, ha⟩ | ⟨_, hv, _, _, hs, ha, hf⟩
    · exact Or.inl ⟨hv, ht, ha⟩
    · exact Or.inr ⟨hv, hs, ha, hf⟩

/-- A finished rollout takes no further step. -/
theorem finished {a x} {w w' : W} {d : Deployment} (hd : w.fam.deployment x.service = some d)
    (hf : d.active = none) : (exec a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, _, _, d', hd', _, _, _, r, hr, _⟩ := (ok ..).1 h
  rw [hd] at hd'; cases hd'
  rw [hf] at hr; cases hr

isi "soracloud::AdvanceSoracloudRollout" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::AdvanceSoracloudRollout {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_release_scope(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_rollout_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn refresh_hosted_lease_status(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn project_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_service_process_generation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_deployment_state(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::impl SoraServiceRolloutStateV1 {"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [monotone, finished]

end Iroha.Isi.Soracloud.Advance
