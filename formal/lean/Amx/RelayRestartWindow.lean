import Amx.RelayRestart

/-! One replacement of a previously durable Unix carrier record, between directory
syncs. A process-visible rename can be read before another system crash. The last
successfully synced mapping remains the conservative recovery floor until the
directory is synced. Every modeled replacement uses one cooperative writer and
a synced, complete candidate on the same filesystem. A fresh reservation has a
separate create-new path. -/

-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn load(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn publish_body(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn inventory(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn reserve_group(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn begin_observation(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn carrier_block(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn write_atomic_from_staging_observed(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn reconcile_atomic_staging(

namespace Amx.RelayRestartWindow
open RelayRestart
open RelayDelivery (Identity Plan Archive evidence)

/-- Both names identify whole files. The floor is the last confirmed durable mapping. -/
structure Window (α : Type u) where
  floor : α
  named : α
  deriving DecidableEq

inductive Event where
  | read
  | processExit
  | systemRestart (keepsVisible : Bool)
  | failureBeforeSync
  | directorySynced
  | reconciliationSynced
  deriving DecidableEq

/-- Successful inventory reconciliation syncs the directory, even with no temporary
file. A refused attempt before that sync does not establish a new durable floor.
A system crash can select the old directory mapping while a rename remains unsealed. -/
def step (w : Window α) : Event → Window α
  | .directorySynced | .reconciliationSynced => ⟨w.named, w.named⟩
  | .systemRestart false => ⟨w.floor, w.floor⟩
  | .read | .processExit | .systemRestart true | .failureBeforeSync => w

def run (w : Window α) : List Event → Window α
  | [] => w
  | e :: es => run (step w e) es

/-- The carrier fast path returns the authenticated already-complete checkpoint
for the selected identity/target. Both the import and the final test are reads. -/
def complete (o : Owner) (id : Identity) (h : Nat) (w : Window Envelope) : Bool :=
  load o w.named == some (.carrier id ⟨h,h⟩)

theorem readonly_preserves (o : Owner) (id : Identity) (h : Nat) (w : Window Envelope) :
    step w .read = w ∧ complete o id h (step w .read) = complete o id h w := ⟨rfl, rfl⟩

private def map (f : α → β) (w : Window α) : Window β := ⟨f w.floor, f w.named⟩

private theorem step_map (f : α → β) (w : Window α) (e : Event) :
    step (map f w) e = map f (step w e) := by
  cases e <;> try rfl
  next keep => cases keep <;> rfl

private theorem run_map (f : α → β) (w : Window α) (es : List Event) :
    run (map f w) es = map f (run w es) := by
  induction es generalizing w with
  | nil => rfl
  | cons e es ih => rw [run, step_map, ih, run]

/-- True precisely when the candidate mapping is still named after this sequence
of observations, restart choices and completed syncs. -/
def keepsCandidate (es : List Event) : Bool := (run ⟨false,true⟩ es).named

theorem visible_after (old candidate : α) (es : List Event) :
    (run ⟨old,candidate⟩ es).named = if keepsCandidate es then candidate else old := by
  let which := fun b : Bool => if b then candidate else old
  exact congrArg Window.named (run_map which ⟨false,true⟩ es)

private theorem old_or_prepared {o p a old act candidate}
    (authorized : prepare o p a old old act = some candidate) (b : Bool) :
    (if b then candidate else old) = old ∨
      prepare o p a old old act = some (if b then candidate else old) := by
  cases b <;> simp [authorized]

/-- Every recovered view, including the durable floor, contains the original
record or the exact prepared replacement. Partial staging bytes are never read. -/
theorem authorized_recovery {o p a old act candidate}
    (authorized : prepare o p a old old act = some candidate) (es : List Event) :
    let w := run ⟨old,candidate⟩ es
    (w.named = old ∨ prepare o p a old old act = some w.named) ∧
    (w.floor = old ∨ prepare o p a old old act = some w.floor) := by
  intro w
  constructor
  · change (run _ es).named = old ∨ prepare o p a old old act = some (run _ es).named
    rw [visible_after]
    exact old_or_prepared authorized _
  · let which := fun b : Bool => if b then candidate else old
    have same : w.floor = which (run ⟨false,true⟩ es).floor :=
      congrArg Window.floor (run_map which ⟨false,true⟩ es)
    rw [same]
    exact old_or_prepared authorized _

/-- Once the directory is synced, subsequent reads and crashes in this replacement
window always reopen that mapping. A later successful publication starts a new window. -/
theorem sealed_permanent (named : α) (es : List Event) : run ⟨named,named⟩ es = ⟨named,named⟩ := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    change run (step ⟨named,named⟩ e) es = _
    cases e <;> try exact ih
    next keep => cases keep <;> exact ih

theorem reconciled_permanent (w : Window α) (es : List Event) :
    run (step w .reconciliationSynced) es = ⟨w.named,w.named⟩ ∧
    run (step w .directorySynced) es = ⟨w.named,w.named⟩ :=
  ⟨sealed_permanent _ _, sealed_permanent _ _⟩

/-- Even an already-observed replacement can roll back before the next directory
sync. When the new mapping survives, its identity rebind still requires the exact
old carrier's authenticated terminal rejection. -/
theorem retry_observations {o p a old before c id candidate}
    (previous : load o old = some (.carrier before c)) (different : before ≠ id)
    (approved : prepare o p a old old (.select id) = some candidate) (es : List Event) :
    evidence p a c.tip before = some false ∧
      load o (run ⟨old,candidate⟩ es).named =
        some (if keepsCandidate es then .signed id else .carrier before c) := by
  obtain ⟨_, _, rejected, next⟩ := reopened_replacement_requires_rejection previous different approved
  refine ⟨rejected, ?_⟩
  rw [visible_after]
  cases keepsCandidate es <;> simp [previous, next]

/-- A subsequent successful reconciliation closes the observation window, making
its surviving filename the input for the next native checkpoint extension. A full
route visit runs this reconciliation while admitting the observation group. -/
def service (o : Owner) (p : Plan) (a : Archive) (id : Identity) (h : Nat)
    (old : Envelope) (events : List Event) : Option Envelope := do
  let candidate ← prepare o p a old old (.advance id h)
  let w := run ⟨old,candidate⟩ events
  return (step w .reconciliationSynced).floor

private def outcome (es : List Event) : Cut × Restart :=
  if keepsCandidate es then (.afterDirectorySync, .process) else (.beforeCreate, .process)

private theorem service_outcome (o p a id h old) (es : List Event) :
    service o p a id h old es = visit o p a id h old (outcome es) := by
  unfold service visit
  cases prepared : prepare o p a old old (.advance id h) with
  | none => rfl
  | some candidate =>
    simp only [step, visible_after]
    cases kept : keepsCandidate es <;> simp [outcome, kept, reconcile, atCut, published]

def services (o : Owner) (p : Plan) (a : Archive) (id : Identity) (h : Nat) :
    Envelope → List (List Event) → Option Envelope
  | old, [] => some old
  | old, es :: rest => do
    let next ← service o p a id h old es
    services o p a id h next rest

private theorem services_outcomes (o p a id h old) (logs : List (List Event)) :
    services o p a id h old logs = visits o p a id h old (logs.map outcome) := by
  induction logs generalizing old with
  | nil => rfl
  | cons es logs ih =>
    simp only [services, List.map_cons, visits, service_outcome]
    cases visit o p a id h old (outcome es) with
    | none => rfl
    | some next => exact ih next

/-- Only windows ending with a *sealed* surviving candidate count toward the
authenticated height. All reads/restarts inside each window are unconstrained. -/
theorem sealed_progress {o p a id h k old} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o old = some (atHeight id h k)) (logs : List (List Event)) :
    ∃ file, services o p a id h old logs = some file ∧ load o file =
      some (atHeight id h (min h (k + (logs.filter keepsCandidate).length))) := by
  have count : retained (logs.map outcome) = (logs.filter keepsCandidate).length := by
    induction logs with
    | nil => rfl
    | cons es logs ih =>
      cases kept : keepsCandidate es <;> simp [outcome, kept, retained, published] at ih ⊢ <;> omega
  rw [services_outcomes, ← count]
  exact restart_progress lo hi le loaded _

/-- Prefixes of the actual open-window event schedules. -/
def histories (events : Nat → List Event) (n : Nat) := (List.range n).map events

private theorem mapped_histories (events : Nat → List Event) (n : Nat) :
    (histories events n).map outcome = history (fun i => outcome (events i)) n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [histories, List.range_succ, List.map_append, List.map_append, List.map_singleton,
      List.map_singleton, history, ← ih]
    rfl

/-- Under recurring successful reconciliation of a surviving candidate, a stable
true locator and an applied carrier result, every sufficiently long prefix recovers
the complete checkpoint durably, even with intervening read-only observations. -/
theorem fair_sealed_recovery {o p a id h k old} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o old = some (atHeight id h k)) (logs : Nat → List Event)
    (fair : ∀ t, ∃ u ≥ t, keepsCandidate (logs u) = true)
    (applied : evidence p a h id = some true) (ordinal : Nat) :
    ∃ n, ∀ j ≥ n, ∃ file c, services o p a id h old (histories logs j) = some file ∧
      load o file = some (.carrier id c) ∧
      RelayDelivery.AtReceipt p a {RelayDelivery.selected id ordinal with cursor := c} true := by
  have recurrence : ∀ t, ∃ u ≥ t,
      published (outcome (logs u)).1 (outcome (logs u)).2 = true := by
    intro t
    obtain ⟨u, hu, yes⟩ := fair t
    exact ⟨u, hu, by simp [outcome, yes, published]⟩
  obtain ⟨n, finish⟩ := fair_restart_recovery lo hi le loaded (fun i => outcome (logs i))
    recurrence applied ordinal
  exact ⟨n, fun j hj => by simpa only [services_outcomes, mapped_histories] using finish j hj⟩

/-- A visible 2/2 checkpoint can pass the read-only completion test. Without
a directory sync a later system restart recovers the older 1/2 checkpoint. -/
theorem observed_complete_then_rollback :
    let o : Owner := ⟨8,14,20⟩
    let p : Plan := ⟨3,7,5,false,11⟩
    let a : Archive := fun _ => []
    let id : Identity := ⟨6,6⟩
    let old : Envelope := ⟨8,14,.carrier id 2,some ⟨20,1,true⟩,true,0⟩
    let candidate : Envelope := ⟨8,14,.carrier id 2,some ⟨20,2,true⟩,true,0⟩
    let observed := run ⟨old,candidate⟩ [.processExit, .read]
    prepare o p a old old (.advance id 2) = some candidate ∧
      complete o id 2 observed = true ∧ observed.floor = old ∧
      load o (step observed (.systemRestart false)).named = some (.carrier id ⟨2,1⟩) ∧
      complete o id 2 (run observed [.reconciliationSynced, .systemRestart false]) = true := by decide

end Amx.RelayRestartWindow
