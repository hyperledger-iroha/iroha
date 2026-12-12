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

def after (s : State) (d : Deployment) (rolled : Bool) (n : Nat) : State :=
  s.commitService d (event d rolled n s.env.height)

/-- Persist the outcome; an unchanged report writes nothing. -/
def commit (x : Report) (d : Deployment) : Outcome → Prog State Unit
  | .unchanged => pure ()
  | .changed l rolled => do
    let w ← view
    let st ← expect d.storage .arithmetic
    let l' ← expect (finish l w.fam.env.height st) .arithmetic
    let n ← expect w.fam.next .policy
    require (x.single && (event (row d l') rolled n w.fam.env.height).valid) .malformed
    let b ← expect (w.fam.activeBundle d) .notFound
    require ((row d l').matches b) .malformed
    setFam (after w.fam (row d l') rolled n)

def Committed (x : Report) (d : Deployment) (o : Outcome) (w w' : W) : Prop :=
  match o with
  | .unchanged => w' = w
  | .changed l rolled => ∃ st, d.storage = some st ∧
      ∃ l', finish l w.fam.env.height st = some l' ∧ ∃ n, w.fam.next = some n ∧ x.single = true ∧
      (event (row d l') rolled n w.fam.env.height).valid = true ∧
      ∃ b, w.fam.activeBundle d = some b ∧ (row d l').matches b = true ∧
      w' = { w with fam := after w.fam (row d l') rolled n }

theorem commit_ok (x d o) (w w' : W) {u : Unit} :
    (commit x d o).run w = .ok (u, w') ↔ Committed x d o w w' := by
  cases o with
  | unchanged => isi_ok [commit, Committed]
  | changed l r => isi_ok [commit, Committed]

theorem commit_within (x d o) : (commit x d o).Within Effects.tables := by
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
  commit x d q

def Step (a : AccountId) (x : Report) (w w' : W) : Prop :=
  shapeOk x = true ∧ ∃ d, w.fam.deployment x.service = some d ∧ ∃ l, d.lease = some l ∧
  x.started = l.started ∧ ∃ o, w.fam.assignment x.service x.version x.slot = some o ∧
  mayReport w.fam a x l o = true ∧ ∃ e, evidence w.fam a x d (isActive a x o) = some e ∧
  ∃ q, apply l x a e w.fam.env.height (liveKeys w.fam d) = some q ∧ Committed x d q w w'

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
    obtain ⟨st, _, l', hf, n, hn, _, _, b, _, _, rfl⟩ := hc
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

isi "soracloud::ReportSoracloudServiceLeaseUsage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ReportSoracloudServiceLeaseUsage {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn write_soracloud_service_lease_usage(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn active_inrou_service_versions(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_active_inrou_replica_assignment(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_active_inrou_replica_assignments(",
    "crates/iroha_data_model/src/soracloud/schema.rs::impl SoraServiceLeaseStateV1 {",
    "crates/iroha_data_model/src/soracloud/deployment.rs::pub fn accounted_storage_bytes("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [accounting]

end Iroha.Isi.Soracloud.LeaseUsage
