import Iroha.Isi.Soracloud.Reconcile

/-!
# Active Inrou assignments

`resolve_active_inrou_placement_record`, `active_inrou_reservation_usage_by_validator` and
`resolve_active_inrou_replica_assignments`. The outer option is a refusal.
-/

namespace Iroha.Isi.Soracloud

/-- `requires_reporting_rollover_for_revision`. Before opening a fresh revision,
reserve room for every slot. Already admitted identities may update their own counters. -/
def Lease.needsRollover (l : Lease) (version : Nat) : Bool :=
  decide (maxCheckpoints ≤ l.checkpoints.length) ||
    (decide (maxCheckpoints < l.checkpoints.length + l.replicas) &&
      !(l.checkpoints.any (·.version == version)))

/-- A first checkpoint in the current epoch cannot consume the space needed by
the rest of its revision. This says nothing about the timing of finalization. -/
theorem first_open_fits {l : Lease} {v : Nat}
    (fresh : l.checkpoints.any (·.version == v) = false)
    (same : l.needsRollover v = false) :
    l.checkpoints.length + l.replicas ≤ maxCheckpoints := by
  simp [Lease.needsRollover, fresh] at same
  omega

/-- `validate_inrou_revision_reporter_capacity`. Matching counters remain reusable
when returning to a prior revision, including its finalized counters. -/
def Lease.reportersFit (l : Lease) (v : Nat) (slots : List Placement) : Bool :=
  let missing := slots.filter (fun p => !l.checkpoints.any (fun c =>
    c.epoch == l.epoch && c.version == v && c.placement.slot == p.slot &&
    c.placement.incarnation == p.incarnation && c.placement.validator == p.validator))
  decide (missing.length ≤ maxCheckpoints - l.checkpoints.length) ||
    (missing.length == slots.length && l.needsRollover v && decide (l.epoch < maxU64))

/-- `validate_soracloud_deployment_lease_volume_bindings`. -/
def Deployment.volumesBound (d : Deployment) (b : Bundle) : Bool :=
  d.volumes.length == b.volumes.length &&
  b.volumes.all (fun v => d.volumes.any (fun s => s.spec == v && s.generation == 1)) &&
  match d.lease with
  | some l => d.volumes.all (fun s => s.started == l.started && s.expires == l.expires)
  | none => true

/-- `inrou_placement_record_at`. Both lookups require the original lease term.
Only routing and mutation authority also require serving status. -/
def State.placementRecordAt (s : State) (service version : Nat) (requireServing : Bool) :
    Option (Option PlacementRecord) :=
  match s.inrou.placements (service, version) with
  | none => some none
  | some r =>
    if !(r.valid && r.service == service && r.version == version) then none else
    match s.deployment service with
    | none => some none
    | some d =>
      if !d.valid || d.active.isSome then none
      else if d.version ≠ version then some none
      else match s.svc.revisions service version with
        | none => none
        | some b =>
          if !(b.admissible && b.service == service && b.version == version && b.runtime == .inrou &&
              b.plane == .http && d.volumesBound b) then none
          else if !d.lease.any (fun l => decide (l.started ≤ s.env.height ∧ s.env.height < l.expires))
            then some none
          else if !d.lease.any (fun l => r.placements.all (·.leaseStarted == l.started)) then none
          else match (if requireServing then d.leaseActive s.env.height else some true) with
            | none => none
            | some false => some none
            | some true =>
              if d.volumes.any (fun v => decide (s.env.height < v.started) ||
                  decide (v.expires ≤ s.env.height)) then some none
              else if r.desired == b.replicas && d.serviceHash == b.serviceHash &&
                  d.containerHash == b.containerHash then some (some r) else none

/-- `resolve_active_inrou_placement_record`. -/
def State.activeRecord (s : State) (service version : Nat) : Option (Option PlacementRecord) :=
  s.placementRecordAt service version true

/-- Reserve every current in-term placement, even while service is suspended or exhausted. -/
def State.activeUsage (s : State) : Option UsageMap :=
  s.svc.deployments.foldlM (fun m d => do
    match ← s.placementRecordAt d.service d.version false with
    | none => return m
    | some r =>
      let b ← s.svc.revisions d.service d.version
      r.placements.foldlM (fun m p => reserveOne m p.validator b) m) (fun _ => {})

/-- `inrou_replica_assignment_has_active_capability` together with the aggregate capacity check. -/
def State.assignmentLive (s : State) (b : Bundle) (u : UsageMap) (p : Placement) : Bool :=
  p.available && b.allows p.validator p.peer &&
  match s.inrou.hosts.find? (·.validator == p.validator), b.cpuCost, b.memoryCost,
      b.replicaStorage with
  | some h, some cpu, some memory, some storage =>
    h.valid && h.peer == p.peer && h.canHost s.env.nowMs && h.isas.contains p.isa &&
    b.guests.any (fun g => g == (p.isa, h.artifact)) && decide (cpu ≤ h.maxCpu) &&
    decide (memory ≤ h.maxMemory) && decide (storage ≤ h.maxStorage) &&
    s.env.peerBound p.validator p.peer && decide ((u p.validator).replicas ≤ h.capacity) &&
    decide ((u p.validator).cpu ≤ h.maxCpu) && decide ((u p.validator).memory ≤ h.maxMemory) &&
    decide ((u p.validator).storage ≤ h.maxStorage)
  | _, _, _, _ => false

/-- `resolve_active_inrou_replica_assignments`. -/
def State.assignments (s : State) (service version : Nat) : Option (List Placement) := do
  match ← s.activeRecord service version with
  | none => return []
  | some r =>
    let b ← s.svc.revisions service version
    let u ← s.activeUsage
    return r.placements.filter (s.assignmentLive b u)

/-- `resolve_active_inrou_replica_assignment`. -/
def State.assignment (s : State) (service version slot : Nat) : Option (Option Placement) :=
  (s.assignments service version).map fun l => l.find? (·.slot == slot)

/-- Every resolved assignment is an available placement of the active record on an allowed host with
an active, peer-bound validator. -/
theorem assignments_live {s : State} {service version : Nat} {l : List Placement}
    (h : s.assignments service version = some l) : ∀ p ∈ l,
      p.available = true ∧ ∃ r b, s.activeRecord service version = some (some r) ∧
        p ∈ r.placements ∧ s.svc.revisions service version = some b ∧
        b.allows p.validator p.peer = true ∧ s.env.peerBound p.validator p.peer = true := by
  unfold State.assignments at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨o, ho, h⟩ := h
  cases o with
  | none => simp at h; subst h; simp
  | some r =>
    simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
    obtain ⟨b, hb, u, _, rfl⟩ := h
    intro p hp
    obtain ⟨hm, hl⟩ := List.mem_filter.1 hp
    unfold State.assignmentLive at hl
    simp only [Bool.and_eq_true] at hl
    obtain ⟨⟨h1, h2⟩, h3⟩ := hl
    refine ⟨h1, r, b, ho, hm, hb, h2, ?_⟩
    split at h3
    · simp only [Bool.and_eq_true] at h3
      exact h3.1.1.1.1.2
    · cases h3

theorem assignment_mem {s : State} {service version slot : Nat} {p : Placement}
    (h : s.assignment service version slot = some (some p)) :
    ∃ l, s.assignments service version = some l ∧ p ∈ l ∧ p.slot = slot := by
  unfold State.assignment at h
  rw [Option.map_eq_some_iff] at h
  obtain ⟨l, hl, hf⟩ := h
  exact ⟨l, hl, List.mem_of_find?_eq_some hf, by simpa using List.find?_some hf⟩

end Iroha.Isi.Soracloud
