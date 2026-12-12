import Iroha.Isi.Soracloud.UsageRules
import Iroha.Isi.Soracloud.ServiceEvents

/-! # `ReportSoracloudServiceLeaseUsage` -/

namespace Iroha.Isi.Soracloud.LeaseUsage
open Usage

/-- The reporter holds the current assignment with the signed incarnation. -/
def isActive (a : AccountId) (x : Report) : Option Placement → Bool
  | none => false
  | some p => p.validator == a && p.incarnation == x.incarnation

/-- Who may report: the assigned, peer-bound active validator with an open report, or a former
reporter that finalizes its own admitted checkpoint of the current epoch. -/
def mayReport (s : State) (a : AccountId) (x : Report) (l : Lease) (o : Option Placement) : Bool :=
  match o with
  | some p =>
    if isActive a x o then !x.final && s.env.activeValidator a && s.env.peerBound a p.peer
    else x.final && l.checkpoints.any (x.owns a) && x.epoch == l.epoch
  | none => x.final && l.checkpoints.any (x.owns a) && x.epoch == l.epoch

/-- Placement evidence of an active reporter; the outer `none` refuses. -/
def evidence (s : State) (a : AccountId) (x : Report) (d : Deployment) (active : Bool) :
    Option (Option Evidence) :=
  if active then do
    let r ← s.inrou.placements (x.service, x.version)
    let p ← r.placements.find? (fun p => p.slot == x.slot && p.incarnation == x.incarnation &&
      p.validator == a)
    if d.active.isSome ∨ d.version ≠ x.version then none
    else if d.leaseActive s.env.height = some true then some (some ⟨p, r.reconciledAt⟩) else none
  else some none

/-- Reporter keys of every live assignment of the service's active revision. -/
def liveKeys (s : State) (d : Deployment) : Option (List (List Nat)) :=
  if d.active.isSome then none
  else (s.assignments d.service d.version).map fun l =>
    l.map fun p => [d.version, p.slot, p.incarnation, p.validator.id]

def row (d : Deployment) (l : Lease) : Deployment := { d with lease := some l }

def event (d : Deployment) (rolled : Bool) (n height : Nat) : ServiceEvent :=
  { d.event (if rolled then .epochRollover else .leaseUsage) n height with
    fromVersion := some d.version, lease := d.lease }

/-- A changed terminal report retires only its own runtime observation. -/
def retireRuntime (a : AccountId) (x : Report) (t : InrouTables) : InrouTables :=
  let k := (x.service, x.version, x.slot)
  match t.runtime k with
  | none => t
  | some r =>
    if x.final = true ∧ r.epoch = x.epoch ∧ r.incarnation = x.incarnation ∧ r.validator = a
    then { t with runtime := upd t.runtime k none }
    else t

theorem retire_matching {a : AccountId} {x : Report} {t : InrouTables} {r : ReplicaRuntime}
    (hr : t.runtime (x.service, x.version, x.slot) = some r)
    (h : x.final = true ∧ r.epoch = x.epoch ∧ r.incarnation = x.incarnation ∧ r.validator = a) :
    (retireRuntime a x t).runtime (x.service, x.version, x.slot) = none := by
  simp only [retireRuntime, hr, if_pos h, upd_same]

theorem keep_successor {a : AccountId} {x : Report} {t : InrouTables} {r : ReplicaRuntime}
    (hr : t.runtime (x.service, x.version, x.slot) = some r)
    (h : ¬(x.final = true ∧ r.epoch = x.epoch ∧ r.incarnation = x.incarnation ∧ r.validator = a)) :
    retireRuntime a x t = t := by
  simp only [retireRuntime, hr, if_neg h]

def placementAfter (s : State) (d : Deployment) (l l' : Lease) : Option InrouTables :=
  if l.status = .active ∧ l'.status ≠ .active then
    ({ s with svc := { s.svc with
        deployments := putDeployment s.svc.deployments (row d l') } }).reconcile.map State.inrou
  else some s.inrou

def after (s : State) (d : Deployment) (rolled : Bool) (n : Nat) (hosts : InrouTables) : State :=
  { s.commitService d (event d rolled n s.env.height) with inrou := hosts }

/-- Persist the outcome; an unchanged report writes nothing. -/
def commit (a : AccountId) (x : Report) (d : Deployment) : Outcome → Prog State Unit
  | .unchanged => pure ()
  | .changed l rolled => do
    let w ← view
    let st ← expect d.storage .arithmetic
    let l' ← expect (finish l w.fam.env.height st) .arithmetic
    let n ← expect w.fam.next .policy
    require (x.single && (event (row d l') rolled n w.fam.env.height).valid) .malformed
    let b ← expect (w.fam.activeBundle d) .notFound
    require ((row d l').matches b) .malformed
    let hosts ← expect (placementAfter w.fam d l l') .policy
    setFam (after w.fam (row d l') rolled n (retireRuntime a x hosts))

def Committed (a : AccountId) (x : Report) (d : Deployment) (o : Outcome) (w w' : W) : Prop :=
  match o with
  | .unchanged => w' = w
  | .changed l rolled => ∃ st, d.storage = some st ∧
      ∃ l', finish l w.fam.env.height st = some l' ∧ ∃ n, w.fam.next = some n ∧ x.single = true ∧
      (event (row d l') rolled n w.fam.env.height).valid = true ∧
      ∃ b, w.fam.activeBundle d = some b ∧ (row d l').matches b = true ∧
      ∃ hosts, placementAfter w.fam d l l' = some hosts ∧
      w' = { w with fam := after w.fam (row d l') rolled n (retireRuntime a x hosts) }

theorem commit_ok (a x d o) (w w' : W) {u : Unit} :
    (commit a x d o).run w = .ok (u, w') ↔ Committed a x d o w w' := by
  cases o with
  | unchanged => isi_ok [commit, Committed]
  | changed l r => isi_ok [commit, Committed]

theorem commit_within (a x d o) : (commit a x d o).Within Effects.tables := by
  cases o <;> (unfold commit; effects)

def shapeOk (x : Report) : Bool :=
  x.nonblank && decide (0 < x.slot) && decide (0 < x.epoch) && decide (0 < x.started)

def exec (a : AccountId) (x : Report) : Prog State Unit := do
  require (shapeOk x) .malformed
  let w ← view
  let d ← expect (w.fam.deployment x.service) .notFound
  let l ← expect d.lease .notFound
  require (x.started == l.started) .malformed
  let o ← expect (w.fam.assignment x.service x.version x.slot) .policy
  require (mayReport w.fam a x l o) .unauthorized
  let e ← expect (evidence w.fam a x d (isActive a x o)) .policy
  let q ← expect (apply l x a e w.fam.env.height (liveKeys w.fam d)) .policy
  commit a x d q

def Step (a : AccountId) (x : Report) (w w' : W) : Prop :=
  shapeOk x = true ∧ ∃ d, w.fam.deployment x.service = some d ∧ ∃ l, d.lease = some l ∧
  x.started = l.started ∧ ∃ o, w.fam.assignment x.service x.version x.slot = some o ∧
  mayReport w.fam a x l o = true ∧ ∃ e, evidence w.fam a x d (isActive a x o) = some e ∧
  ∃ q, apply l x a e w.fam.env.height (liveKeys w.fam d) = some q ∧ Committed a x d q w w'

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, commit_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [commit_within]

/-- The reporter is the assigned active validator with its bound peer, or it owns an admitted
checkpoint of the current epoch and only finalizes it. -/
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    (∃ p, w.fam.assignment x.service x.version x.slot = some (some p) ∧ p.validator = a ∧
      p.incarnation = x.incarnation ∧ w.fam.env.activeValidator a = true ∧
      w.fam.env.peerBound a p.peer = true ∧ x.final = false) ∨
    (x.final = true ∧ ∃ d l c, w.fam.deployment x.service = some d ∧ d.lease = some l ∧
      c ∈ l.checkpoints ∧ c.placement.validator = a ∧ c.epoch = l.epoch) := by
  obtain ⟨_, d, hd, l, hl, _, o, ho, hm, _⟩ := (ok ..).1 h
  have former : (x.final && l.checkpoints.any (x.owns a) && x.epoch == l.epoch) = true →
      x.final = true ∧ ∃ d l c, w.fam.deployment x.service = some d ∧ d.lease = some l ∧
        c ∈ l.checkpoints ∧ c.placement.validator = a ∧ c.epoch = l.epoch := by
    intro hf
    simp only [Bool.and_eq_true, List.any_eq_true, beq_iff_eq] at hf
    obtain ⟨⟨h1, c, hc, ho⟩, he⟩ := hf
    simp only [Report.owns, Bool.and_eq_true, beq_iff_eq] at ho
    exact ⟨h1, d, l, c, hd, hl, hc, ho.2, ho.1.1.1.1.trans he⟩
  unfold mayReport at hm
  cases o with
  | none => exact Or.inr (former hm)
  | some p =>
    dsimp only at hm
    by_cases ha : isActive a x (some p) = true
    · rw [if_pos ha] at hm
      simp only [Bool.and_eq_true, Bool.not_eq_true'] at hm
      simp only [isActive, Bool.and_eq_true, beq_iff_eq] at ha
      exact Or.inl ⟨p, ho, ha.1, ha.2, hm.1.2, hm.2, hm.1.1⟩
    · rw [if_neg ha] at hm
      exact Or.inr (former hm)

/-- A reporter that still holds the current placement cannot finalize its checkpoint. -/
theorem active_open {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {p : Placement} (hp : w.fam.assignment x.service x.version x.slot = some (some p))
    (ha : isActive a x (some p) = true) : x.final = false := by
  obtain ⟨_, _, _, _, _, _, _, ho, hm, _⟩ := (ok ..).1 h
  rw [hp] at ho
  cases ho
  simp only [mayReport, ha, if_true, Bool.and_eq_true, Bool.not_eq_true'] at hm
  exact hm.1.1

/-- Usage accounting: an accepted report either writes nothing or keeps the lease incarnation, its
prepaid balance and expiry, never lowers the epoch or the billed usage, and records exactly the
settled plus checkpointed bytes. A rollover loses no byte. -/
theorem accounting {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w' = w ∨ ∃ d l l', w.fam.deployment x.service = some d ∧ d.lease = some l ∧
      w'.fam.deployment d.service = some (row d l') ∧ l'.started = l.started ∧
      l'.prepaid = l.prepaid ∧ l'.expires = l.expires ∧ l.epoch ≤ l'.epoch ∧
      l.settled ≤ l'.settled ∧ l'.accounted = l'.settled + l'.checkpointBytes ∧
      l.settled + l.checkpointBytes ≤ l'.accounted ∧
      (l'.epoch ≠ l.epoch → l'.settled = l.settled + l.checkpointBytes ∧
        ∀ c ∈ l.checkpoints, c.final = true) ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, d, hd, l, hl, _, o, _, _, e, _, q, hq, hc⟩ := (ok ..).1 h
  cases q with
  | unchanged => exact Or.inl hc
  | changed l₁ rolled =>
    obtain ⟨st, _, l', hf, n, hn, _, _, b, _, _, hosts, _, rfl⟩ := hc
    obtain ⟨a1, a2, a3, _, a5, a6, a7⟩ := apply_spec hq
    obtain ⟨f1, f2, f3, f4, f5, f6, f7⟩ := finish_spec hf
    refine Or.inr ⟨d, l, l', hd, hl, (deployment_commit _ _ _ _).trans (if_pos rfl),
      f3.trans a1, f4.trans a2, f5.trans a3, ?_, ?_, ?_, ?_, ?_, (State.next_eq hn).2⟩
    · cases rolled
      · rw [f1, (a7 rfl).1]; exact Nat.le_refl _
      · rw [f1, (a6 rfl).1]; exact Nat.le_succ _
    · cases rolled
      · rw [f2, (a7 rfl).2]; exact Nat.le_refl _
      · rw [f2, (a6 rfl).2.1]; exact Nat.le_add_right _ _
    · rw [f6, f2, f7]
    · rw [f6]; exact a5
    · intro hne
      cases rolled
      · exact absurd (f1.trans (a7 rfl).1) hne
      · exact ⟨f2.trans (a6 rfl).2.1, (a6 rfl).2.2.2⟩

/-- Repeating the same report writes nothing: replay cannot bill twice. -/
theorem replay_is_noop {l : Lease} {x : Report} {a : AccountId} {e : Option Evidence}
    {height : Nat} {live} {c : Checkpoint} (he : x.epoch = l.epoch)
    (hc : l.checkpoints.find? (x.owns a) = some c) (hb : x.bytes = c.bytes)
    (hf : x.final = c.final) : apply l x a e height live = some .unchanged := by
  unfold apply
  rw [if_pos he, hc]
  exact if_pos ⟨hb, hf⟩

/-- Finalization can charge only the reporter's outstanding one-block window, even after delay. -/
theorem terminal_charge {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hf : x.final = true) {d : Deployment} {l : Lease} {c : Checkpoint}
    (hd : w.fam.deployment x.service = some d) (hl : d.lease = some l)
    (he : x.epoch = l.epoch) (hc : l.checkpoints.find? (x.owns a) = some c) :
    x.bytes - c.bytes ≤ min (w.fam.env.height - c.updatedAt) 1 * maxEgressPerBlock := by
  obtain ⟨_, _, hd', _, hl', _, _, _, _, _, _, _, hq, _⟩ := (ok ..).1 h
  rw [hd] at hd'; cases hd'
  rw [hl] at hl'; cases hl'
  unfold apply at hq
  rw [if_pos he, hc] at hq
  dsimp only at hq
  split at hq
  · rename_i hsame
    simp [hsame.1]
  · split at hq
    · rename_i hu
      exact Usage.terminal_bound hu hf
    · cases hq

/-- After a changed terminal report, no runtime row at this key can still describe
the reporter that just finalized. Duplicate reports leave the state untouched. -/
theorem terminal_health {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hf : x.final = true) :
    w' = w ∨ ∀ r, w'.fam.inrou.runtime (x.service, x.version, x.slot) = some r →
      ¬(r.epoch = x.epoch ∧ r.incarnation = x.incarnation ∧ r.validator = a) := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, q, _, hc⟩ := (ok ..).1 h
  cases q with
  | unchanged => exact Or.inl hc
  | changed l rolled =>
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, hosts, _, rfl⟩ := hc
    right
    intro r hr hm
    change (retireRuntime a x hosts).runtime (x.service, x.version, x.slot) = some r at hr
    cases hb : hosts.runtime (x.service, x.version, x.slot) with
    | none => simp [retireRuntime, hb] at hr
    | some old =>
      by_cases hs : x.final = true ∧ old.epoch = x.epoch ∧ old.incarnation = x.incarnation ∧
          old.validator = a
      · rw [retire_matching (a := a) (x := x) hb hs] at hr
        cases hr
      · rw [keep_successor (a := a) (x := x) hb hs, hb] at hr
        cases hr
        exact hs ⟨hf, hm⟩

/-- Every mutation retains a valid partition, including terminal updates and epoch changes. -/
theorem shares {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w' = w ∨ ∃ d st l, w.fam.deployment x.service = some d ∧ d.storage = some st ∧
      w'.fam.deployment d.service = some (row d l) ∧ l.allocated st = true := by
  obtain ⟨_, d, hd, _, _, _, _, _, _, _, _, q, _, hc⟩ := (ok ..).1 h
  cases q with
  | unchanged => exact Or.inl hc
  | changed l₁ rolled =>
    obtain ⟨st, hst, l', hf, _, _, _, _, _, _, _, _, _, rfl⟩ := hc
    exact Or.inr ⟨d, st, l', hd, hst, (deployment_commit _ _ _ _).trans (if_pos rfl),
      finish_allocated hf⟩

/-- A changed deployment can afford the sum of all nonempty replica sets'
slot charges, with one MiB ceiling over settled and current usage. -/
theorem conserved {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w' = w ∨ ∃ d st l, w.fam.deployment x.service = some d ∧ d.storage = some st ∧
      w'.fam.deployment d.service = some (row d l) ∧ ∃ budget, l.egressBudget st = some budget ∧
      (0 < l.replicas →
        let total := l.settled + ((List.range' 1 l.replicas).map l.slotBytes).sum
        total ≤ maxU128 ∧ ceilDiv total mib * l.egressPrice ≤ budget) := by
  obtain he | ⟨d, st, l, hd, hs, hd', ha⟩ := shares h
  · exact Or.inl he
  unfold Lease.allocated at ha
  split at ha
  · contradiction
  rename_i budget hb
  refine Or.inr ⟨d, st, l, hd, hs, hd', budget, hb, ?_⟩
  intro hp
  let totals := (List.range' 1 l.replicas).map l.slotBytes
  have size : totals.length = l.replicas := by simp [totals]
  have ne : totals ≠ [] := by
    intro hn
    rw [hn, List.length_nil] at size
    omega
  have hall := List.all_eq_true.mp (Bool.and_eq_true_iff.mp ha).1
  obtain ⟨k, hk, hm⟩ := List.mem_map.mp (List.max_mem ne)
  exact l.aggregate_bound budget (totals.max ne) totals (hm ▸ hall k hk) size
    (fun _ hv => List.le_max_of_mem hv)

/-- The first accepted opening for a revision in the current reporting epoch
leaves enough table entries for every other replica in the revision. -/
theorem first_reporter_capacity {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d : Deployment} (hd : w.fam.deployment x.service = some d)
    {l : Lease} (hl : d.lease = some l) (he : x.epoch = l.epoch)
    (fresh : l.checkpoints.any (·.version == x.version) = false) :
    l.checkpoints.length + l.replicas ≤ maxCheckpoints := by
  obtain ⟨_, d₀, hd₀, l₀, hl₀, _, _, _, _, e, _, _, hq, _⟩ := (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  rw [hl] at hl₀; cases hl₀
  apply first_open_fits fresh
  cases hf : l.checkpoints.find? (x.owns a) with
  | some c =>
    have hc := List.find?_some hf
    simp only [Report.owns, Bool.and_eq_true] at hc
    have ht : l.checkpoints.any (·.version == x.version) = true :=
      List.any_eq_true.2 ⟨c, List.mem_of_find?_eq_some hf, hc.1.1.1.2⟩
    rw [fresh] at ht
    cases ht
  | none =>
    cases hr : l.needsRollover x.version with
    | false => rfl
    | true => cases e <;> simp [Usage.apply, he, hf, hr] at hq

isi "soracloud::ReportSoracloudServiceLeaseUsage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ReportSoracloudServiceLeaseUsage {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn refresh_hosted_lease_status(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn write_soracloud_service_lease_usage(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn maximum_reporter_delta(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn active_inrou_service_versions(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_active_inrou_replica_assignment(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_active_inrou_replica_assignments(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn resolve_inrou_assignments_with_reservations(",
    "crates/iroha_data_model/src/soracloud/schema.rs::impl SoraServiceLeaseStateV1 {",
    "crates/iroha_data_model/src/soracloud/schema.rs::fn hosted_fixed_cost(",
    "crates/iroha_data_model/src/soracloud/deployment.rs::pub fn accounted_storage_bytes("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority, active_open]
  invariant := [accounting, shares]
  conservation := [conserved]
  property := [terminal_charge, terminal_health, first_reporter_capacity]

end Iroha.Isi.Soracloud.LeaseUsage
