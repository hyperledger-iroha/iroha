import Iroha.Isi.Soracloud.State

/-!
# Inrou placement reconciliation

`reconcile_inrou_service_placements` with its helpers. `none` is a refusal of the instruction.
-/

namespace Iroha.Isi.Soracloud

/-- `SoraInrouHostCapabilityRecordV1::validate`. -/
def Host.valid (h : Host) : Bool :=
  h.fmtOk && h.isas.length == 1 && decide (0 < h.advertisedAt) &&
  decide (h.advertisedAt ≤ h.heartbeatExpires) &&
  decide (h.heartbeatExpires ≤ h.advertisedAt + maxAdvertMs) && h.capacity == 1 &&
  decide (260 ≤ h.maxCpu) &&
  decide (402653184 ≤ h.maxMemory) && decide (4096 ≤ h.maxStorage)

/-- `can_host_replicas_at`. -/
def Host.canHost (h : Host) (now : Nat) : Bool := h.valid && h.activeAt now

theorem Host.withdraw_ended (h : Host) (now : Nat) : h.withdraw.canHost now = false := by
  simp [Host.canHost, Host.activeAt, Host.withdrawn, Host.withdraw]

theorem Host.valid_bound {h : Host} (hv : h.valid = true) :
    h.heartbeatExpires ≤ h.advertisedAt + maxAdvertMs := by
  simp only [Host.valid, Bool.and_eq_true, decide_eq_true_eq] at hv
  exact hv.1.1.1.1.2

/-- When a watermark lapses, every advert that it refused has expired as well. -/
theorem Host.lapsed_covers {x y : Host} {now : Nat} (hy : y.lapsed now = true)
    (hx : x.valid = true) (hle : x.advertisedAt ≤ y.advertisedAt) : x.activeAt now = false := by
  have hb := Host.valid_bound hx
  simp only [Host.lapsed, decide_eq_true_eq] at hy
  simp only [Host.activeAt, Bool.and_eq_false_iff, decide_eq_false_iff_not]
  exact Or.inr (by omega)

theorem Host.active_unlapsed {h : Host} {now : Nat} (hv : h.valid = true)
    (ha : h.activeAt now = true) : h.lapsed now = false := by
  cases hl : h.lapsed now with
  | false => rfl
  | true => rw [Host.lapsed_covers hl hv (Nat.le_refl _)] at ha; cases ha

structure Usage where
  replicas : Nat := 0
  cpu : Nat := 0
  memory : Nat := 0
  storage : Nat := 0
  deriving DecidableEq, Repr

abbrev UsageMap := AccountId → Usage

/-- `inrou_per_replica_storage_bytes`. -/
def Bundle.replicaStorage (b : Bundle) : Option Nat :=
  (b.volumes.filter (·.perReplica)).foldlM (fun t v => addMax maxU64 t v.maxBytes) b.ephemeral

/-- `checked_inrou_host_reservation_usage`. -/
def Usage.add (u : Usage) (b : Bundle) : Option Usage := do
  let n ← addMax maxU16 u.replicas 1
  let cpu ← addMax maxU64 u.cpu (← b.cpuCost)
  let memory ← addMax maxU64 u.memory (← b.memoryCost)
  let storage ← addMax maxU64 u.storage (← b.replicaStorage)
  return ⟨n, cpu, memory, storage⟩

def reserveOne (m : UsageMap) (a : AccountId) (b : Bundle) : Option UsageMap :=
  (Usage.add (m a) b).map fun u => fun a' => if a' = a then u else m a'

/-- `inrou_host_reservation_usage_fits_capability`. -/
def Host.fits (h : Host) (u : Usage) (now : Nat) : Bool :=
  h.canHost now && decide (u.replicas ≤ h.capacity) && decide (u.cpu ≤ h.maxCpu) &&
  decide (u.memory ≤ h.maxMemory) && decide (u.storage ≤ h.maxStorage)

/-- `select_inrou_guest_isa_for_host`: x86-64 first, then AArch64. -/
def Host.selectIsa (h : Host) (b : Bundle) : Option Nat :=
  [0, 1].find? fun isa => h.isas.contains isa && b.guests.any (fun g => g == (isa, h.artifact))

/-- `inrou_host_supports_bundle`. -/
def Host.supports (h : Host) (b : Bundle) (u : Usage) (now : Nat) : Option (Option Nat) :=
  if !h.canHost now then some none
  else if b.runtime ≠ .inrou ∨ b.plane ≠ .http then some none
  else match h.selectIsa b with
    | none => some none
    | some isa => (u.add b).map fun next => if h.fits next now then some isa else none

def Bundle.allows (b : Bundle) (a : AccountId) (peer : Nat) : Bool := b.targets.contains (a, peer)

/-- After selection succeeds, both rules retain withdrawals up to the watermark deadline.
Only the governed owner extends this to expired adverts and hosts that lost their peer. -/
def Env.keepAdvert (e : Env) (h : Host) : Bool :=
  if e.inrouWatermarks = some true ∨ h.withdrawn = true then !h.lapsed e.nowMs
  else h.canHost e.nowMs && e.peerBound h.validator h.peer

theorem Env.keepAdvert_live {e : Env} {h : Host} (hc : h.canHost e.nowMs = true)
    (hb : e.peerBound h.validator h.peer = true) : e.keepAdvert h = true := by
  have hv := hc
  simp only [Host.canHost, Bool.and_eq_true] at hv
  have hl := Host.active_unlapsed hv.1 hv.2
  unfold Env.keepAdvert
  split
  · simp [hl]
  · simp [hc, hb]

/-- A retained host without a peer binding is withdrawn. Withdrawing an already withdrawn
row preserves its signing time and its heartbeat expiry. -/
def State.sweptHosts (s : State) : List Host :=
  (s.inrou.hosts.filter s.env.keepAdvert).map fun h =>
    if s.env.peerBound h.validator h.peer = true then h else h.withdraw

/-- The swept adverts that may host replicas. -/
def State.liveHosts (s : State) : List Host :=
  s.inrou.hosts.filter fun h => h.canHost s.env.nowMs && s.env.peerBound h.validator h.peer

/-- `exact_inrou_placement_host_is_eligible`. -/
def State.exactEligible (s : State) (b : Bundle) (p : Placement) (u : Usage) : Bool :=
  match s.liveHosts.find? (·.validator == p.validator) with
  | none => false
  | some h => b.runtime == .inrou && b.plane == .http && b.allows p.validator p.peer &&
      h.peer == p.peer && h.fits u s.env.nowMs && h.isas.contains p.isa &&
      b.guests.any (fun g => g == (p.isa, h.artifact)) && s.env.peerBound p.validator p.peer

/-- `ActiveInrouPlacementContext`. -/
structure Ctx where
  dep : Deployment
  bundle : Bundle
  lease : Lease
  serving : Bool
  prev : List Placement

/-- Every unexpired Inrou lease retains its original host reservations.
Only a serving lease can make those slots available or select new ones. -/
def State.context (s : State) (d : Deployment) : Option (Option Ctx) :=
  match d.lease with
  | none => some none
  | some l =>
    if l.expires ≤ s.env.height then some none else
    match d.leaseActive s.env.height with
    | none => none
    | some serving =>
      if d.active.isSome then none else
      match s.svc.revisions d.service d.version with
      | none => none
      | some b =>
        if b.runtime ≠ .inrou ∨ b.plane ≠ .http then some none
        else some (some ⟨d, b, l, serving, match s.inrou.placements (d.service, d.version) with
          | some r => r.placements
          | none => []⟩)

/-- All contexts in storage order. -/
def State.contexts (s : State) : Option (List Ctx) :=
  ((s.svc.deployments.mergeSort (fun a b => decide (a.service ≤ b.service))).mapM s.context).map
    (·.filterMap id)

/-- Placements of the same lease incarnation inside the replica range. -/
def Ctx.retained (c : Ctx) : List Placement :=
  c.prev.filter fun p => p.leaseStarted == c.lease.started && decide (p.slot ≤ c.bundle.replicas)

/-- Reserve every retained assignment before any new selection. -/
def reserveAll (cs : List Ctx) (m : UsageMap) : Option UsageMap :=
  cs.foldlM (fun m c => c.retained.foldlM (fun m p => reserveOne m p.validator c.bundle) m) m

/-- Iterate the manifest's bounded, distinct targets and look up each live advert.
The host table is keyed by validator and the signed peer must match. -/
def State.targetHosts (s : State) (b : Bundle) : List Host :=
  b.targets.filterMap fun target =>
    (s.liveHosts.find? (·.validator == target.1)).filter (·.peer == target.2)

/-- `eligible_validator_count`. -/
def State.eligibleCount (s : State) (b : Bundle) : Option Nat :=
  (s.targetHosts b).foldlM (fun n h =>
    (h.supports b {} s.env.nowMs).map fun r => if r.isSome then n + 1 else n) 0

structure Cand where
  host : Host
  isa : Nat
  digest : Nat

/-- Higher digest, then lower ISA, then lower account. -/
def Cand.better (a b : Cand) : Bool :=
  decide (b.digest < a.digest) || (a.digest == b.digest &&
    (decide (a.isa < b.isa) || (a.isa == b.isa && decide (a.host.validator.id ≤ b.host.validator.id))))

/-- The preferred candidate host for one slot, or none. -/
def State.best (s : State) (c : Ctx) (slot : Nat) (m : UsageMap) (used : List AccountId) :
    Option (Option Cand) :=
  (s.targetHosts c.bundle).foldlM (fun acc h =>
    if used.contains h.validator then some acc
    else (h.supports c.bundle (m h.validator) s.env.nowMs).map fun r =>
      match r with
      | none => acc
      | some isa =>
        let cand : Cand := ⟨h, isa,
          s.env.placementDigest c.dep.service c.dep.version slot h.validator⟩
        match acc with
        | none => some cand
        | some old => if cand.better old then some cand else some old) none

structure Slots where
  usage : UsageMap
  used : List AccountId
  placed : List Placement

/-- `select_inrou_replica_placement`. -/
def State.selectSlot (s : State) (c : Ctx) (slot : Nat) (st : Slots) : Option Slots := do
  match ← s.best c slot st.usage st.used with
  | none => return st
  | some cand =>
    let tx ← s.env.txHash
    let usage ← reserveOne st.usage cand.host.validator c.bundle
    let p : Placement :=
      { slot := slot, leaseStarted := c.lease.started, available := true
        incarnation := s.env.incarnationHash tx (c.dep.service, c.dep.version)
          (c.lease.started, slot) (cand.host.validator, cand.host.peer, cand.isa)
        validator := cand.host.validator, peer := cand.host.peer, isa := cand.isa }
    return ⟨usage, st.used ++ [p.validator], st.placed ++ [p]⟩

/-- The previous assignment of the slot under this lease incarnation. -/
def Ctx.previous (c : Ctx) (slot : Nat) : Option Placement :=
  (c.prev.find? (·.slot == slot)).filter (·.leaseStarted == c.lease.started)

/-- Retain the exact host. Inactive leases cannot acquire a new slot. -/
def State.fillSlot (s : State) (c : Ctx) (reserved : UsageMap) (st : Slots) (slot : Nat) :
    Option Slots :=
  match c.previous slot with
  | some p =>
    let p' := { p with available := c.serving && s.exactEligible c.bundle p (reserved p.validator) }
    some ⟨st.usage, st.used ++ [p.validator], st.placed ++ [p']⟩
  | none => if c.serving then s.selectSlot c slot st else some st

/-- `SoraInrouServicePlacementRecordV1::validate` (numeric and uniqueness part). -/
def PlacementRecord.valid (r : PlacementRecord) : Bool :=
  decide (0 < r.desired) && decide (0 < r.reconciledAt) &&
  decide (r.placements.length ≤ r.desired) &&
  decide ((r.placements.filter (·.available)).length ≤ r.eligible) &&
  r.placements.all (fun p => decide (0 < p.slot) && decide (p.slot ≤ r.desired) &&
    decide (0 < p.leaseStarted)) &&
  decide (r.placements.map (·.validator)).Nodup && decide (r.placements.map (·.peer)).Nodup

/-- `record_inrou_service_placement` keeps the previous timestamp when only time changed.
The diagnostic string is a function of the counts and placements. -/
def State.reconciliationTime (s : State) (r : PlacementRecord) : Nat :=
  match s.inrou.placements (r.service, r.version) with
  | some prev =>
    if prev = { r with reconciledAt := prev.reconciledAt } then prev.reconciledAt else r.reconciledAt
  | none => r.reconciledAt

theorem unchanged_placement_time {s : State} {r prev : PlacementRecord}
    (h : s.inrou.placements (r.service, r.version) = some prev)
    (he : prev = { r with reconciledAt := prev.reconciledAt }) :
    s.reconciliationTime r = prev.reconciledAt := by
  unfold State.reconciliationTime
  rw [h]
  exact if_pos he

/-- One service: fill slots `1..=replicas` and build the record. -/
def State.placeService (s : State) (reserved : UsageMap) (m : UsageMap) (c : Ctx) :
    Option (UsageMap × PlacementRecord) := do
  let eligible ← (if c.serving then s.eligibleCount c.bundle else some 0)
  let st ← (List.range' 1 c.bundle.replicas).foldlM (s.fillSlot c reserved) ⟨m, [], []⟩
  let r : PlacementRecord :=
    { service := c.dep.service, version := c.dep.version, desired := c.bundle.replicas
      eligible := eligible, placements := st.placed, reconciledAt := max s.env.nowMs 1 }
  return (st.usage, { r with reconciledAt := s.reconciliationTime r })

def State.placeAll (s : State) (reserved : UsageMap) : List Ctx → UsageMap →
    Option (List PlacementRecord)
  | [], _ => some []
  | c :: cs, m => do
    let (m', r) ← s.placeService reserved m c
    let rest ← s.placeAll reserved cs m'
    return r :: rest

def lookupRecord (rs : List PlacementRecord) (k : Nat × Nat) : Option PlacementRecord :=
  rs.find? fun r => (r.service, r.version) == k

/-- Replica runtime rows survive only under their exact available assignment. -/
def keepRuntime (rs : List PlacementRecord) (old : Nat × Nat × Nat → Option ReplicaRuntime)
    (k : Nat × Nat × Nat) : Option ReplicaRuntime :=
  (old k).filter fun r =>
    match (lookupRecord rs (k.1, k.2.1)).bind (fun p => p.placements.find? (·.slot == k.2.2)) with
    | none => false
    | some p => p.available && r.incarnation == p.incarnation && r.validator == p.validator &&
        r.peer == p.peer && r.isa == p.isa

/-- `reconcile_inrou_service_placements`. -/
def State.reconcile (s : State) : Option State := do
  let _ ← s.env.inrouWatermarks
  let cs ← s.contexts
  let reserved ← reserveAll cs (fun _ => {})
  let rs ← s.placeAll reserved cs reserved
  if rs.all (·.valid) then
    some { s with inrou := { hosts := s.sweptHosts, placements := lookupRecord rs
                             runtime := keepRuntime rs s.inrou.runtime } }
  else none

end Iroha.Isi.Soracloud
