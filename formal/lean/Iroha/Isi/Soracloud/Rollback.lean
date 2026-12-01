import Iroha.Isi.Soracloud.Upgrade

/-! # `RollbackSoracloudService` -/

namespace Iroha.Isi.Soracloud.Rollback
open Admit

structure Args where
  service : Nat
  target : Nat
  signed : AccountId → Bool
  /-- Nonblank target and canonical stored text. -/
  fmtOk : Bool

def row (d : Deployment) (b : Bundle) (x : Args) (n p : Nat) (l : Option Lease)
    (v : List VolumeState) : Deployment :=
  { d with
    version := x.target, serviceHash := b.serviceHash, containerHash := b.containerHash
    process := p, processSeq := n, active := none, last := none, lease := l, volumes := v }

def event (d : Deployment) (old n height : Nat) : ServiceEvent :=
  { d.event .rollback n height with fromVersion := some old, lease := d.lease }

def after (s : State) (d' : Deployment) (old n : Nat) : State :=
  s.commitService d' (event d' old n s.env.height)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  let w ← view
  let d ← expect (w.fam.deployment x.service) .notFound
  require x.fmtOk .malformed
  require (x.target != d.version) .policy
  let cur ← expect (w.fam.activeBundle d) .notFound
  let b ← expect (w.fam.svc.revisions d.service x.target) .notFound
  require b.supported .policy
  require (cur.sameIdentity b) .policy
  require (b.materialsOk d.configs d.secrets) .malformed
  let p ← expect (Upgrade.nextProcess d.process) .policy
  let n ← expect w.fam.next .policy
  let l ← expect (buildLease b (some d) w.fam.env.height false) .arithmetic
  let v ← expect (buildVolumes b l (some d)) .policy
  require ((row d b x n p l v).matches b) .malformed
  require (event (row d b x n p l v) d.version n w.fam.env.height).valid .malformed
  setFam (after w.fam (row d b x n p l v) d.version n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.signed a = true ∧
  ∃ d, w.fam.deployment x.service = some d ∧ x.fmtOk = true ∧ (x.target != d.version) = true ∧
  ∃ cur, w.fam.activeBundle d = some cur ∧ ∃ b, w.fam.svc.revisions d.service x.target = some b ∧
  b.supported = true ∧ cur.sameIdentity b = true ∧ b.materialsOk d.configs d.secrets = true ∧
  ∃ p, Upgrade.nextProcess d.process = some p ∧ ∃ n, w.fam.next = some n ∧
  ∃ l, buildLease b (some d) w.fam.env.height false = some l ∧
  ∃ v, buildVolumes b l (some d) = some v ∧ (row d b x n p l v).matches b = true ∧
  (event (row d b x n p l v) d.version n w.fam.env.height).valid = true ∧
  w' = { w with fam := after w.fam (row d b x n p l v) d.version n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]

theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

theorem find_service {s : State} {k : Nat} {d : Deployment} (h : s.deployment k = some d) :
    d.service = k := by
  have := List.find?_some (show s.svc.deployments.find? _ = some d from h)
  simpa using this

/-- A rollback re-activates an admitted revision under a new process generation, the revision count
and the material generations unchanged, and clears the rollout. -/
theorem advances {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d d', w.fam.deployment x.service = some d ∧ w'.fam.deployment x.service = some d' ∧
      d'.version = x.target ∧ x.target ≠ d.version ∧ d'.process = d.process + 1 ∧
      d'.revisions = d.revisions ∧ d'.configGen = d.configGen ∧ d'.secretGen = d.secretGen ∧
      d'.active = none ∧ w'.fam.seq = w.fam.seq + 1 ∧ w'.fam.svc.revisions = w.fam.svc.revisions := by
  obtain ⟨_, _, d, hd, _, hne, cur, _, b, _, _, _, _, p, hp, n, hn, l, _, v, _, _, _, rfl⟩ :=
    (ok ..).1 h
  refine ⟨d, row d b x n p l v, hd, ?_, rfl, by simpa using hne, (Upgrade.nextProcess_eq hp).2,
    rfl, rfl, rfl, rfl, (State.next_eq hn).2, rfl⟩
  exact (deployment_commit _ _ _ _).trans (if_pos (find_service hd))

/-- The lease incarnation, reporting epoch, settled usage and checkpoints survive a rollback. -/
theorem lease_kept {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d : Deployment} (hd : w.fam.deployment x.service = some d) {l : Lease}
    (hl : d.lease = some l) {b : Bundle} (hb : w.fam.svc.revisions d.service x.target = some b)
    (hp : b.plane = .http) :
    ∃ d' l', w'.fam.deployment x.service = some d' ∧ d'.lease = some l' ∧ l'.started = l.started ∧
      l'.epoch = l.epoch ∧ l'.settled = l.settled ∧ l'.checkpoints = l.checkpoints ∧
      l.prepaid ≤ l'.prepaid ∧ l.expires ≤ l'.expires := by
  obtain ⟨_, _, d₀, hd₀, _, _, _, _, b₀, hb₀, _, _, _, p, _, n, _, l₀, hl₀, v, _, _, _, rfl⟩ :=
    (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  rw [hb] at hb₀; cases hb₀
  obtain ⟨l', rfl, a1, a2, a3, a4, _, a6, a7, _⟩ := buildLease_keeps hl hp hl₀
  exact ⟨row d b x n p (some l') v, l',
    (deployment_commit _ _ _ _).trans (if_pos (find_service hd)), rfl, a1, a2, a3, a4, a6, a7⟩

/-- FINDING. A rollback changes the active revision but neither carries nor reconciles the Inrou
placement: the record of the abandoned revision stays and no record exists for the active one, so
the placement table no longer references active revisions. World restore rejects such a state. -/
theorem stale_placement_counterexample {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d : Deployment} (hd : w.fam.deployment x.service = some d) {r : PlacementRecord}
    (hr : w.fam.inrou.placements (x.service, d.version) = some r) : ¬ PlacementsCurrent w'.fam := by
  obtain ⟨_, _, d₀, hd₀, _, hne, _, _, b, _, _, _, _, p, _, n, _, l, _, v, _, _, _, rfl⟩ :=
    (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  intro hc
  obtain ⟨e, he, hk⟩ := hc (x.service, d.version) r hr
  simp only [Prod.mk.injEq] at hk
  rcases List.mem_cons.1 (show e ∈ putDeployment w.fam.svc.deployments (row d b x n p l v) from he)
    with rfl | he
  · have : d.version = x.target := hk.2
    rw [bne_iff_ne] at hne
    exact hne this.symm
  · have := (List.mem_filter.1 he).2
    rw [bne_iff_ne] at this
    exact this ((find_service hd).trans hk.1 |>.symm)

/-- The abandoned record is therefore not a previous placement of the active revision: the next
reconciliation sees no retained host for any slot unless the target revision has its own record. -/
theorem placement_not_carried {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.fam.inrou = w.fam.inrou := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (ok ..).1 h
  rfl

isi "soracloud::RollbackSoracloudService" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RollbackSoracloudService {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_rollback_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn load_admitted_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_service_process_generation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_state(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn validate_soracloud_service_revision_identity("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [advances, lease_kept]
  property := [stale_placement_counterexample, placement_not_carried]

end Iroha.Isi.Soracloud.Rollback
