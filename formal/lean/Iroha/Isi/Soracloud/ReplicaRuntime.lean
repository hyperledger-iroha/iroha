import Iroha.Isi.Soracloud.Assignments
import Iroha.Isi.Soracloud.InrouHost

/-! # `SetSoracloudInrouReplicaRuntimeState` and `ClearSoracloudInrouReplicaRuntimeState` -/

namespace Iroha.Isi.Soracloud.Replica
open InrouHost

namespace SetRuntime
structure Args where
  state : ReplicaRuntime
  fmtOk : Bool

/-- `SoraInrouReplicaRuntimeStateV1::validate`. -/
def Args.valid (x : Args) : Bool :=
  x.fmtOk && decide (0 < x.state.slot) && decide (x.state.loadBps ≤ 10000) &&
  decide (0 < x.state.updatedAt) && decide (0 < x.state.epoch) && decide (0 < x.state.process)

def Checkpoint.of (c : Checkpoint) (r : ReplicaRuntime) (a : AccountId) : Bool :=
  c.epoch == r.epoch && c.version == r.version && c.placement.slot == r.slot &&
  c.placement.incarnation == r.incarnation && c.placement.validator == a

/-- A serving replica needs its own open checkpoint at exactly the reported byte count. -/
def servingOk (l : Lease) (r : ReplicaRuntime) (a : AccountId) : Bool :=
  !r.serving || match l.checkpoints.find? (Checkpoint.of · r a) with
    | none => false
    | some c => !c.final && r.bytes == c.bytes

def matchesPlacement (r : ReplicaRuntime) (p : Placement) : Bool :=
  r.incarnation == p.incarnation && r.validator == p.validator && r.peer == p.peer && r.isa == p.isa

/-- The observation is not from the future and is newer than the retained one. -/
def newer (s : State) (r : ReplicaRuntime) : Bool :=
  decide (r.updatedAt ≤ s.env.nowMs) &&
  match s.inrou.runtime (r.service, r.version, r.slot) with
  | none => true
  | some prev => decide (prev.updatedAt < r.updatedAt) && decide (prev.configGen ≤ r.configGen)

def after (s : State) (r : ReplicaRuntime) : State :=
  { s with inrou := { s.inrou with
      runtime := upd s.inrou.runtime (r.service, r.version, r.slot) (some r) } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  require x.valid .malformed
  let w ← view
  let o ← expect (w.fam.assignment x.state.service x.state.version x.state.slot) .policy
  let p ← expect o .notFound
  require (p.validator == a) .unauthorized
  require (w.fam.env.activeValidator a) .unauthorized
  require (w.fam.env.peerBound a p.peer) .policy
  require (matchesPlacement x.state p) .malformed
  require p.available .malformed
  let d ← expect (w.fam.deployment x.state.service) .notFound
  require (d.active.isNone && d.version == x.state.version) .malformed
  let l ← expect d.lease .notFound
  require (x.state.epoch == l.epoch) .malformed
  require (x.state.process == d.process) .malformed
  require (decide (x.state.configGen ≤ d.configGen)) .malformed
  require (newer w.fam x.state) .malformed
  require (p.leaseStarted == l.started) .malformed
  require (servingOk l x.state a) .policy
  let b ← expect (w.fam.svc.revisions x.state.service x.state.version) .notFound
  require (x.state.bundleHash == b.bundleHash) .malformed
  setFam (after w.fam x.state)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧ x.valid = true ∧
  ∃ o, w.fam.assignment x.state.service x.state.version x.state.slot = some o ∧
  ∃ p, o = some p ∧ p.validator = a ∧ w.fam.env.activeValidator a = true ∧
  w.fam.env.peerBound a p.peer = true ∧ matchesPlacement x.state p = true ∧ p.available = true ∧
  ∃ d, w.fam.deployment x.state.service = some d ∧ d.active.isNone = true ∧
  d.version = x.state.version ∧ ∃ l, d.lease = some l ∧ x.state.epoch = l.epoch ∧
  x.state.process = d.process ∧ x.state.configGen ≤ d.configGen ∧ newer w.fam x.state = true ∧
  p.leaseStarted = l.started ∧ servingOk l x.state a = true ∧
  ∃ b, w.fam.svc.revisions x.state.service x.state.version = some b ∧
  x.state.bundleHash = b.bundleHash ∧ w' = { w with fam := after w.fam x.state }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, runtimeAuthority_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within]

/-- Only the validator the ledger placed on this slot, with its bound peer, may publish. -/
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.env.activeValidator a = true ∧ x.state.validator = a ∧
      ∃ p, w.fam.assignment x.state.service x.state.version x.state.slot = some (some p) ∧
        p.validator = a ∧ w.fam.env.peerBound a p.peer = true := by
  obtain ⟨_, _, o, ho, p, rfl, e, hv, hb, hm, _⟩ := (ok ..).1 h
  simp only [matchesPlacement, Bool.and_eq_true, beq_iff_eq] at hm
  exact ⟨hv, hm.1.1.2.trans e, p, ho, e, hb⟩

/-- A serving row is backed by the validator's own open checkpoint with equal bytes. -/
theorem serving {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hs : x.state.serving = true) : ∃ d l c, w.fam.deployment x.state.service = some d ∧
      d.lease = some l ∧ c ∈ l.checkpoints ∧ c.placement.validator = a ∧ c.final = false ∧
      c.bytes = x.state.bytes := by
  obtain ⟨_, _, _, _, p, rfl, _, _, _, _, _, d, hd, _, _, l, hl, _, _, _, _, _, hserve, _⟩ :=
    (ok ..).1 h
  unfold servingOk at hserve
  rw [hs] at hserve
  simp only [Bool.not_true, Bool.false_or] at hserve
  split at hserve
  · cases hserve
  · rename_i c hc
    simp only [Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq] at hserve
    have hk := List.find?_some hc
    simp only [Checkpoint.of, Bool.and_eq_true, beq_iff_eq] at hk
    exact ⟨d, l, c, hd, hl, List.mem_of_find?_eq_some hc, hk.2, hserve.1, hserve.2.symm⟩

/-- An observation describes the running process, never claims a configuration that the service does
not have, and is strictly newer than the row that it replaces. -/
theorem monotone {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    (∃ d, w.fam.deployment x.state.service = some d ∧ x.state.process = d.process ∧
      x.state.configGen ≤ d.configGen) ∧ x.state.updatedAt ≤ w.fam.env.nowMs ∧
      ∀ r, w.fam.inrou.runtime (x.state.service, x.state.version, x.state.slot) = some r →
        r.updatedAt < x.state.updatedAt ∧ r.configGen ≤ x.state.configGen := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, d, hd, _, _, l, _, _, hp, hc, hn, _⟩ := (ok ..).1 h
  simp only [newer, Bool.and_eq_true, decide_eq_true_eq] at hn
  refine ⟨⟨d, hd, hp, hc⟩, hn.1, fun r hr => ?_⟩
  have h2 := hn.2
  rw [hr] at h2
  simpa using h2
end SetRuntime

namespace ClearRuntime
structure Args where
  service : Nat
  version : Nat
  slot : Nat
  incarnation : Nat
  /-- Process and time of the observation to clear. -/
  process : Nat
  updatedAt : Nat
  nonblank : Bool

def Args.key (x : Args) : Nat × Nat × Nat := (x.service, x.version, x.slot)

def after (s : State) (k : Nat × Nat × Nat) : State :=
  { s with inrou := { s.inrou with runtime := upd s.inrou.runtime k none } }

/-- Compare-and-swap removal; an absent row is an accepted no-op. -/
def clear (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  match w.fam.inrou.runtime x.key with
  | none => pure ()
  | some r =>
    require (r.validator == a) .unauthorized
    require (r.incarnation == x.incarnation && r.process == x.process &&
      r.updatedAt == x.updatedAt) .malformed
    setFam (after w.fam x.key)

def Cleared (a : AccountId) (x : Args) (w w' : W) : Prop :=
  match w.fam.inrou.runtime x.key with
  | none => w' = w
  | some r => r.validator = a ∧ r.incarnation = x.incarnation ∧ r.process = x.process ∧
      r.updatedAt = x.updatedAt ∧ w' = { w with fam := after w.fam x.key }

theorem clear_ok (a x) (w w' : W) {u : Unit} :
    (clear a x).run w = .ok (u, w') ↔ Cleared a x w w' := by
  unfold clear Cleared
  rw [bind_ok_iff]
  simp only [view_ok_iff, exists_and_left, exists_eq_left, and_assoc]
  cases h : w.fam.inrou.runtime x.key with
  | none => isi_ok [pure_ok_iff]
  | some r => isi_ok [pure_ok_iff]

theorem clear_within (a x) : (clear a x).Within Effects.tables := by unfold clear; effects

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  require x.nonblank .malformed
  require (decide (0 < x.slot)) .malformed
  clear a x

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧ x.nonblank = true ∧
    0 < x.slot ∧ Cleared a x w w' := by
  isi_ok [exec, runtimeAuthority_ok, clear_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within, clear_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true := ((ok ..).1 h).1

/-- A row is removed only by its own validator and only when the instruction names that exact
observation: its placement incarnation, process and time. -/
theorem owner_only {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) {r : ReplicaRuntime}
    (hr : w.fam.inrou.runtime x.key = some r) :
    r.validator = a ∧ r.incarnation = x.incarnation ∧ r.process = x.process ∧
      r.updatedAt = x.updatedAt ∧ w'.fam.inrou.runtime x.key = none := by
  have hc := ((ok ..).1 h).2.2.2
  unfold Cleared at hc
  rw [hr] at hc
  obtain ⟨h1, h2, h3, h4, rfl⟩ := hc
  exact ⟨h1, h2, h3, h4, upd_same _ _ _⟩
end ClearRuntime

isi "soracloud::SetSoracloudInrouReplicaRuntimeState" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::SetSoracloudInrouReplicaRuntimeState {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_active_inrou_replica_assignment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn write_soracloud_inrou_replica_runtime_state(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_active_inrou_replica_assignments(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn resolve_inrou_assignments_with_reservations(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_active_inrou_placement_record(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn inrou_placement_record_at(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn inrou_replica_assignment_has_active_capability(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn active_inrou_reservation_usage_by_validator("]
  model := SetRuntime.exec
  characterization := [SetRuntime.ok]
  effects := [SetRuntime.within]
  authority := [SetRuntime.authority]
  invariant := [SetRuntime.serving, SetRuntime.monotone]

isi "soracloud::ClearSoracloudInrouReplicaRuntimeState" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ClearSoracloudInrouReplicaRuntimeState {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn clear_soracloud_inrou_replica_runtime_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn inrou_replica_runtime_key("]
  model := ClearRuntime.exec
  characterization := [ClearRuntime.ok]
  effects := [ClearRuntime.within]
  authority := [ClearRuntime.authority]
  invariant := [ClearRuntime.owner_only]

end Iroha.Isi.Soracloud.Replica
