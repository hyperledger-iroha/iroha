import Iroha.Isi.Soracloud.Rollback

/-! # `AdvanceSoracloudRollout` -/

namespace Iroha.Isi.Soracloud.Advance

structure Args where
  service : Nat
  /-- Creation sequence named by the rollout handle. -/
  handle : Nat
  /-- Audit sequence of the rollout state that this step continues. -/
  expected : Nat
  healthy : Bool
  promote : Option Nat
  signed : AccountId → Bool
  fmtOk : Bool

/-- A healthy step. -/
def promoteTo (r : Rollout) (p n : Nat) : Rollout :=
  { r with traffic := p, stage := if p = 100 then .promoted else .canary, failures := 0, updated := n }

/-- Block time of the step that wrote the retained rollout, from its audit event. -/
def stepTime (s : State) (service : Nat) (r : Rollout) : Option Nat :=
  ((s.svc.events.find? (·.seq == r.updated)).filter (·.service == service)).map (·.atMs)

/-- `health_failures_after`: an unhealthy step later than the health window starts a new run. -/
def failuresAfter (r : Rollout) (prev now : Nat) : Nat :=
  if r.window * 1000 < now - prev then 1 else min (r.failures + 1) maxU32

/-- An unhealthy step that brings the run to `f` failures, before the threshold is examined. -/
def failOnce (r : Rollout) (f n : Nat) : Rollout := { r with failures := f, updated := n }

/-- The activated baseline row with the finished rollout. -/
def rolledBackRow (d : Deployment) (r : Rollout) (f n : Nat) : Deployment :=
  { d with last := some { failOnce r f n with stage := .rolledBack, traffic := 0 } }

/-- The next deployment row and the audit action; `none` refuses. -/
def next (s : State) (manager : Bool) (x : Args) (d : Deployment) (r : Rollout) (n f : Nat) :
    Option (Deployment × ServiceAction) :=
  match x.promote with
  | some p =>
    if p < r.traffic ∨ p < r.canary then none
    else some ({ d with
      active := if p = 100 then none else some (promoteTo r p n)
      last := some (promoteTo r p n) }, .rollout)
  | none =>
    if f < r.maxFailures then
      some ({ d with active := some (failOnce r f n), last := some (failOnce r f n) }, .rollout)
    else (Rollback.activate s manager d r.baseline n).map fun d' => (rolledBackRow d' r f n, .rollback)

def event (d' : Deployment) (action : ServiceAction) (old n : Nat) (env : Env) : ServiceEvent :=
  { d'.event action n env with fromVersion := some old, rollout := d'.last }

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
  require (r.updated == x.expected) .policy
  let prev ← expect (stepTime w.fam x.service r) .policy
  let n ← expect w.fam.next .policy
  let q ← expect (next w.fam (w.authz.holds a manage) x d r n
    (failuresAfter r prev w.fam.env.nowMs)) .policy
  let b ← expect (w.fam.svc.revisions q.1.service q.1.version) .notFound
  require (q.1.matches b) .malformed
  require (event q.1 q.2 d.version n w.fam.env).valid .malformed
  setFam (w.fam.commitService q.1 (event q.1 q.2 d.version n w.fam.env))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  serviceOp w a x.service .release = true ∧ x.signed a = true ∧ x.fmtOk = true ∧ x.promote.getD 0 ≤ 100 ∧
  x.healthy = x.promote.isSome ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ cur, w.fam.activeBundle d = some cur ∧ (cur.runtime != .inrou) = true ∧
  ∃ r, d.active = some r ∧ r.created = x.handle ∧ r.updated = x.expected ∧
  ∃ prev, stepTime w.fam x.service r = some prev ∧ ∃ n, w.fam.next = some n ∧
  ∃ q, next w.fam (w.authz.holds a manage) x d r n (failuresAfter r prev w.fam.env.nowMs) = some q ∧
  ∃ b, w.fam.svc.revisions q.1.service q.1.version = some b ∧ q.1.matches b = true ∧
  (event q.1 q.2 d.version n w.fam.env).valid = true ∧
  w' = { w with fam := w.fam.commitService q.1 (event q.1 q.2 d.version n w.fam.env) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]

theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    serviceOp w a x.service .release = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- What one accepted step does to the rollout: the identity never changes, a healthy step never
lowers traffic, an unhealthy one counts a failure or rolls back to the recorded baseline. -/
theorem next_spec {s : State} {m : Bool} {x : Args} {d : Deployment} {r : Rollout} {n f : Nat}
    {q : Deployment × ServiceAction} (h : next s m x d r n f = some q) :
    q.1.service = d.service ∧ q.1.configGen = d.configGen ∧ q.1.revisions = d.revisions ∧
    q.1.fhe = d.fhe ∧
    ∃ r', q.1.last = some r' ∧ r'.created = r.created ∧ r'.baseline = r.baseline ∧
      r'.candidate = r.candidate ∧ r'.updated = n ∧
      ((q.2 = .rollout ∧ q.1.version = d.version ∧ q.1.process = d.process ∧ r.traffic ≤ r'.traffic ∧
          (q.1.active = none ∨ q.1.active = some r')) ∨
       (q.2 = .rollback ∧ q.1.version = r.baseline ∧ q.1.process = d.process + 1 ∧
          r'.traffic = 0 ∧ r'.stage = .rolledBack ∧ q.1.active = none ∧
          r.maxFailures ≤ r'.failures ∧ r'.failures = f ∧
          ∃ d', Rollback.activate s m d r.baseline n = some d' ∧ q.1 = rolledBackRow d' r f n)) := by
  unfold next at h
  split at h
  · rename_i p hp
    split at h
    · cases h
    · rename_i hge
      simp only [Option.some.injEq] at h
      subst h
      refine ⟨rfl, rfl, rfl, rfl, promoteTo r p n, rfl, rfl, rfl, rfl, rfl,
        Or.inl ⟨rfl, rfl, rfl, ?_, ?_⟩⟩
      · simp only [not_or, Nat.not_lt] at hge; exact hge.1
      · by_cases h100 : p = 100
        · exact Or.inl (if_pos h100)
        · exact Or.inr (if_neg h100)
  · split at h
    · simp only [Option.some.injEq] at h
      subst h
      exact ⟨rfl, rfl, rfl, rfl, failOnce r f n, rfl, rfl, rfl, rfl, rfl,
        Or.inl ⟨rfl, rfl, rfl, Nat.le_refl _, Or.inr rfl⟩⟩
    · rename_i hf
      rw [Option.map_eq_some_iff] at h
      obtain ⟨d', ha, rfl⟩ := h
      obtain ⟨_, _, p, _, _, _, _, _, _, hp, _, rfl⟩ := Rollback.activate_spec ha
      exact ⟨rfl, rfl, rfl, rfl, { failOnce r f n with stage := .rolledBack, traffic := 0 }, rfl, rfl,
        rfl, rfl, rfl, Or.inr ⟨rfl, rfl, (Upgrade.nextProcess_eq hp).2, rfl, rfl, rfl,
          Nat.not_lt.1 hf, rfl, _, ha, rfl⟩⟩

/-- The rollout state machine is monotone. -/
theorem monotone {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d r d' r', w.fam.deployment x.service = some d ∧ d.active = some r ∧ r.created = x.handle ∧
      r.updated = x.expected ∧ r'.updated = w.fam.seq + 1 ∧ w'.fam.deployment x.service = some d' ∧ d'.last = some r' ∧ r'.created = r.created ∧
      w'.fam.seq = w.fam.seq + 1 ∧ d.process ≤ d'.process ∧
      ((d'.version = d.version ∧ r.traffic ≤ r'.traffic ∧ (d'.active = none ∨ d'.active = some r')) ∨
        (d'.version = r.baseline ∧ r'.stage = .rolledBack ∧ d'.active = none ∧
          r.maxFailures ≤ r'.failures)) := by
  obtain ⟨_, _, _, _, _, d, hd, _, _, _, r, hr, hh, hu, _, _, n, hn, q, hq, b, _, _, _, rfl⟩ :=
    (ok ..).1 h
  obtain ⟨e1, _, _, _, r', h1, h2, _, _, h3, hcase⟩ := next_spec hq
  refine ⟨d, r, q.1, r', hd, hr, hh, hu, h3.trans (State.next_eq hn).2, ?_, h1, h2,
    (State.next_eq hn).2, ?_, ?_⟩
  · exact (deployment_commit _ _ _ _).trans (if_pos (e1.trans (Rollback.find_service hd)))
  · rcases hcase with ⟨_, _, hp, _⟩ | ⟨_, _, hp, _⟩ <;> rw [hp]
    · exact Nat.le_refl _
    · exact Nat.le_succ _
  · rcases hcase with ⟨_, hv, _, ht, ha⟩ | ⟨_, hv, _, _, hs, ha, hf, _⟩
    · exact Or.inl ⟨hv, ht, ha⟩
    · exact Or.inr ⟨hv, hs, ha, hf⟩

/-- A finished rollout takes no further step. -/
theorem finished {a x} {w w' : W} {d : Deployment} (hd : w.fam.deployment x.service = some d)
    (hf : d.active = none) : (exec a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, _, _, d', hd', _, _, _, r, hr, _⟩ := (ok ..).1 h
  rw [hd] at hd'; cases hd'
  rw [hf] at hr; cases hr

/-- One signed step never runs twice in a row. It names the audit sequence that it continues, and in
every state whose events are not newer than the sequence (`Fresh`) the step moves past it. -/
theorem no_replay {a a' x} {w w' w'' : W} (hf : ∀ e ∈ w.fam.svc.events, e.seq ≤ w.fam.seq)
    (h : (exec a x).run w = .ok ((), w')) : (exec a' x).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, _, _, d, hd, _, _, _, r, hr, _, hu, _, ht, _⟩ := (ok ..).1 h
  have hle : r.updated ≤ w.fam.seq := by
    unfold stepTime at ht
    rw [Option.map_eq_some_iff] at ht
    obtain ⟨e, he, _⟩ := ht
    have hfind := Option.eq_some_of_filter_eq_some he
    have hs : e.seq = r.updated := by simpa using List.find?_some hfind
    exact hs ▸ hf e (List.mem_of_find?_eq_some hfind)
  obtain ⟨_, _, d₁, r₁, _, _, _, _, h3, hd₁, hl₁, _, _, _, hcase⟩ := monotone h
  obtain ⟨d₂, r₂, _, _, hd₂, hr₂, _, hu₂, _⟩ := monotone h2
  rw [hd₁] at hd₂
  cases hd₂
  rcases hcase with ⟨_, _, ha | ha⟩ | ⟨_, _, ha, _⟩
  · rw [ha] at hr₂; cases hr₂
  · rw [ha] at hr₂; cases hr₂; omega
  · rw [ha] at hr₂; cases hr₂

/-- When a step changes the version, the baseline passed every check of a signed rollback: it is
supported on this chain, finds its materials, and fits the retained lease and hosts. -/
theorem automatic_rollback_checked {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d d' : Deployment} (hd : w.fam.deployment x.service = some d)
    (hd' : w'.fam.deployment x.service = some d') (hv : d'.version ≠ d.version) :
    ∃ b l, w.fam.svc.revisions d.service d'.version = some b ∧ b.supported w.fam.svc.taira = true ∧
      b.materialsOk d'.configs d'.secrets = true ∧
      buildLease b (some d) w.fam.env.height false = some l ∧
      Upgrade.capacity w.fam d b l = true := by
  obtain ⟨_, _, _, _, _, d₀, hd₀, _, _, _, r, _, _, _, _, _, n, _, q, hq, _, _, _, _, rfl⟩ :=
    (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  obtain ⟨e1, _, _, _, _, _, _, _, _, _, hcase⟩ := next_spec hq
  have hq' : q.1 = d' := Option.some.inj (((deployment_commit _ _ _ _).trans
    (if_pos (e1.trans (Rollback.find_service hd)))).symm.trans hd')
  subst hq'
  rcases hcase with ⟨_, he, _⟩ | ⟨_, he, _, _, _, _, _, _, d₁, ha, hrow⟩
  · exact absurd he hv
  · obtain ⟨_, b, _, l, _, hb, _, hs, hm, _, hl, rfl⟩ := Rollback.activate_spec ha
    refine ⟨b, l, he ▸ hb, hs, ?_, Upgrade.switchLease_ok hl⟩
    rw [hrow]
    exact hm

/-- Failures that lie further apart than the health window never add up to a rollback. -/
theorem isolated_failure {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d d' : Deployment} (hd : w.fam.deployment x.service = some d)
    (hd' : w'.fam.deployment x.service = some d') {r : Rollout} (hr : d.active = some r)
    {prev : Nat} (hp : stepTime w.fam x.service r = some prev)
    (hw : r.window * 1000 < w.fam.env.nowMs - prev) (hm : 1 < r.maxFailures) :
    d'.version = d.version := by
  obtain ⟨_, _, _, _, _, d₀, hd₀, _, _, _, r₀, hr₀, _, _, prev₀, hp₀, n, _, q, hq, _, _, _, _, rfl⟩ :=
    (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  rw [hr] at hr₀; cases hr₀
  rw [hp] at hp₀; cases hp₀
  obtain ⟨e1, _, _, _, _, _, _, _, _, _, hcase⟩ := next_spec hq
  have hq' : q.1 = d' := Option.some.inj (((deployment_commit _ _ _ _).trans
    (if_pos (e1.trans (Rollback.find_service hd)))).symm.trans hd')
  subst hq'
  rcases hcase with ⟨_, he, _⟩ | ⟨_, _, _, _, _, _, hmax, hfail, _⟩
  · exact he
  · rw [hfail, failuresAfter, if_pos hw] at hmax
    omega

isi "soracloud::AdvanceSoracloudRollout" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::AdvanceSoracloudRollout {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_release_scope(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_rollout_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn activate_retained_revision(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_inrou_revision_capacity(",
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
  invariant := [monotone, finished, no_replay, automatic_rollback_checked, isolated_failure]

end Iroha.Isi.Soracloud.Advance
