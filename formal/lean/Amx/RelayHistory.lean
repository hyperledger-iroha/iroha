import Amx.RelayRestart

/-! Publication histories of one existing ordinary AMX carrier file on Unix. The two
records are the last guaranteed durable directory mapping and the currently visible
mapping. The writer holds the original lock across inventory, digest comparison and
rename. Inventory synchronizes the *directory*, even when it finds zero staging files.
The model starts after the original slot is durable and ends before retirement.

Assumptions are atomic same-directory replacement, completed file sync before rename,
directory-sync persistence, original route/key and cooperative ownership. Uncertain
power recovery may retain the visible name without proving it durable against a second
power loss. Read-only observations and releases of a process do not advance the durable
floor. Source reauthorization, journal selection and successful native import/export are
the same boundaries as in RelayDelivery and RelayRestart. The native step gates the attempt before inventory.
RelayHistoricalHandoff.publication_gate models this shared check. -/

-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn publish_body(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn inventory(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn reserve_group(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn acquire(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn compare_and_publish(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn rebind_after_durable_rejected_attempt(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn rebind_after_durable_expiry(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn verified_expiry(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn decode_checked(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn verify_step(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn advance_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn carrier_block(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn write_atomic_from_staging_observed(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn reconcile_atomic_staging(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn sync(&self) -> io::Result<()> {

namespace Amx.RelayHistory

open RelayRestart (Owner Envelope Action load prepare atHeight)
open RelayDelivery (Plan Archive Identity)

structure Store (α : Type) where
  durable : α
  visible : α
  deriving DecidableEq

def closed (x : α) : Store α := ⟨x,x⟩

/-- The pre-CAS inventory has already synced the predecessor. The post-rename
sync makes the new record durable if it completes. -/
def rename (s : Store α) (next : α) (directorySynced : Bool) : Store α :=
  ⟨if directorySynced then next else s.visible, next⟩

inductive Event where
  | observe
  | inventorySync
  | powerLoss (visibleSurvives : Bool)
  | attempt (expected : Envelope) (action : Action) (directorySynced : Bool)
  deriving DecidableEq

/-- An attempt enters the locked inventory and completes its directory sync before
the digest comparison. Failures before that sync are observable stutters; failures
between that sync and rename have the inventorySync effect. A stale digest thus may
be refused *after* the current visible mapping has already become durable. -/
def handle (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope) : Event → Store Envelope
  | .observe => s
  | .inventorySync => closed s.visible
  | .powerLoss true => s
  | .powerLoss false => closed s.durable
  | .attempt expected act synced =>
    match prepare o p a expected s.visible act with
    | none => closed s.visible
    | some next => rename s next synced

/-- A publication edge is admitted by the native digest and carrier transition
gates. Only authentic journal choices backed by fresh source authorization are
submitted for a genuine identity replacement. -/
def Edge (o : Owner) (p : Plan) (a : Archive) (old next : Envelope) : Prop :=
  ∃ act, prepare o p a old old act = some next

inductive Chain (o : Owner) (p : Plan) (a : Archive) (start : Envelope) : Envelope → Prop where
  | initial : Chain o p a start start
  | append {old next} : Chain o p a start old → Edge o p a old next → Chain o p a start next

def Window (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope) : Prop :=
  s.durable = s.visible ∨ Edge o p a s.durable s.visible

private theorem bridge {o p a s} (w : Window o p a s) : Chain o p a s.durable s.visible := by
  rcases w with eq | edge
  · rw [eq]; exact .initial
  · exact .append .initial edge

private theorem Chain.trans {o p a x y z} (p₁ : Chain o p a x y) (p₂ : Chain o p a y z) :
    Chain o p a x z := by
  induction p₂ with
  | initial => exact p₁
  | append _ edge ih => exact .append ih edge

private theorem prepared_edge {o p a expected old act next}
    (ok : prepare o p a expected old act = some next) : Edge o p a old next := by
  by_cases eq : expected=old
  · subst expected; exact ⟨act,ok⟩
  · rw [RelayRestart.stale_comparison_refuses eq] at ok
    contradiction

private theorem handle_safe {o p a s} (w : Window o p a s) (e : Event) :
    let t := handle o p a s e
    Chain o p a s.durable t.durable ∧ Window o p a t := by
  have prior := bridge w
  cases e with
  | observe => exact ⟨.initial,w⟩
  | inventorySync => exact ⟨prior,.inl rfl⟩
  | powerLoss keeps =>
    cases keeps
    · exact ⟨.initial,.inl rfl⟩
    · exact ⟨.initial,w⟩
  | attempt expected act synced =>
    cases result : prepare o p a expected s.visible act with
    | none => simpa [handle,result] using And.intro prior (Or.inl (rfl : s.visible = s.visible) :
        Window o p a (closed s.visible))
    | some next =>
      have edge := prepared_edge result
      cases synced
      · simpa [handle,result,rename,Window] using And.intro prior
          (Or.inr edge : s.visible = next ∨ Edge o p a s.visible next)
      · simpa [handle,result,rename,Window] using
          (Chain.append prior edge)

def history (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope) (events : List Event) :=
  events.foldl (handle o p a) s

/-- Every recovered durable mapping descends by authorized CAS operations from the
previous durable mapping. The live mapping is at most one admitted edge ahead, even
after successive uncertain renames, stale attempts, and repeated power failures. -/
theorem history_window {o p a s} (w : Window o p a s) (events : List Event) :
    let t := history o p a s events
    Chain o p a s.durable t.durable ∧ Window o p a t ∧ Chain o p a s.durable t.visible := by
  induction events generalizing s with
  | nil => exact ⟨.initial,w,bridge w⟩
  | cons e es ih =>
    obtain ⟨next,win⟩ := handle_safe w e
    obtain ⟨later,last,seen⟩ := ih win
    exact ⟨next.trans later,last,next.trans seen⟩

/-- A second rename based on still-visible contents must pass inventory sync. Subsequent
power loss can restore that exact CAS predecessor, never an earlier durable ancestor. -/
theorem successive_unsealed {o p a s act₁ act₂ first second}
    (p₁ : prepare o p a s.visible s.visible act₁ = some first)
    (p₂ : prepare o p a first first act₂ = some second) :
    let twice := history o p a s [.attempt s.visible act₁ false, .attempt first act₂ false]
    twice = ⟨first,second⟩ ∧ handle o p a twice (.powerLoss false) = closed first ∧
      Edge o p a s.visible first ∧ Edge o p a first second := by
  simp only [history, List.foldl_cons, List.foldl_nil, handle, p₁, p₂, rename, Bool.false_eq_true,
    ↓reduceIte, true_and]
  exact ⟨prepared_edge p₁, prepared_edge p₂⟩

theorem uncertain_read_then_power (o p a) (s : Store Envelope) :
    history o p a s [.powerLoss true, .observe, .powerLoss false] = closed s.durable := rfl

theorem stale_writer_seals {o p a s expected} (stale : expected ≠ s.visible) (act synced) :
    handle o p a s (.attempt expected act synced) = closed s.visible := by
  simp [handle, RelayRestart.stale_comparison_refuses stale]

/-- Once a different identity is visible, the old rejection is still authenticated at
the exact predecessor. A power failure can expose only that predecessor or its replacement.
An inventory synchronized after rename prevents a subsequent power loss reverting it. -/
theorem replacement_window {o p a s old c id candidate}
    (saved : load o s.visible = some (.carrier old c)) (distinct : old ≠ id)
    (ok : prepare o p a s.visible s.visible (.select id) = some candidate) :
    let t := handle o p a s (.attempt s.visible (.select id) false)
    RelayDelivery.evidence p a c.tip old = some false ∧ c.tip = c.target ∧
      load o (handle o p a t (.powerLoss false)).visible = some (.carrier old c) ∧
      load o (handle o p a t (.powerLoss true)).visible = some (.signed id) ∧
      handle o p a (handle o p a t .inventorySync) (.powerLoss false) = closed candidate := by
  obtain ⟨_, exactTip, rejected, got⟩ := RelayRestart.reopened_replacement_requires_rejection saved distinct ok
  simp [handle, ok, rename, closed, saved, got, exactTip]
  simpa only [exactTip] using rejected

/-- Both publications can lose their directory sync. Losing the expiry rename
restores the previous carrier. Once the replacement is visible, even a power
loss can only restore the authenticated expiry or keep its signed successor. -/
theorem expired_replacement_window {o p a s old c id checked candidate}
    (proof : RelayDelivery.AuthenticatedExpiry a)
    (saved : load o s.visible = some (.carrier old c)) (distinct : old ≠ id)
    (expired : prepare o p a s.visible s.visible (.expire proof.read) = some checked)
    (retry : prepare o p a checked checked (.select id) = some candidate) :
    let first := handle o p a s (.attempt s.visible (.expire proof.read) false)
    let next := handle o p a first (.attempt checked (.select id) false)
    (∀ h, ¬ RelayDelivery.Occurs a old.signedHash h) ∧
      load o (handle o p a first (.powerLoss false)).visible = some (.carrier old c) ∧
      load o (handle o p a next (.powerLoss false)).visible = some (.expired old proof.read) ∧
      load o (handle o p a next (.powerLoss true)).visible = some (.signed id) ∧
      handle o p a (handle o p a next .inventorySync) (.powerLoss false) = closed candidate := by
  obtain ⟨_, _, imported⟩ := RelayRestart.expiry_publication proof saved expired
  obtain ⟨_, _, absent, got⟩ :=
    RelayRestart.reopened_expiry_requires_absence proof imported distinct retry
  refine ⟨absent, ?_⟩
  simp [handle, expired, retry, rename, closed, saved, imported, got]

inductive WalkEvent where
  | pause
  | inventory
  | power (visibleSurvives : Bool)
  | service (directorySynced : Bool)
  deriving DecidableEq

/-- Service includes a successful original inventory and proof service. At the target
a read-only observation alone is pause. When inventory is serviced at the target the
existing name is synced without requiring a new write. -/
def request (id : Identity) (h : Nat) (s : Store Envelope) : WalkEvent → Event
  | .pause => .observe
  | .inventory => .inventorySync
  | .power keeps => .powerLoss keeps
  | .service synced => .attempt s.visible (.advance id h) synced

def walk (o : Owner) (p : Plan) (a : Archive) (id : Identity) (h : Nat)
    (s : Store Envelope) (events : List WalkEvent) : Store Envelope :=
  events.foldl (fun st e => handle o p a st (request id h st e)) s

def counter (h : Nat) (s : Store Nat) : WalkEvent → Store Nat
  | .pause | .power true => s
  | .inventory => closed s.visible
  | .power false => closed s.durable
  | .service synced => rename s (min h (s.visible+1)) synced

def counters (h : Nat) (s : Store Nat) (events : List WalkEvent) := events.foldl (counter h) s

private def HeightBounds (h : Nat) (s : Store Nat) : Prop :=
  s.durable ≤ s.visible ∧ s.visible ≤ s.durable+1 ∧ s.visible ≤ h

private def Tracks (o : Owner) (id : Identity) (h : Nat) (s : Store Envelope) (k : Store Nat) : Prop :=
  load o s.durable = some (atHeight id h k.durable) ∧
  load o s.visible = some (atHeight id h k.visible)

private theorem advanced {o p a id h k file} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o file = some (atHeight id h k)) :
    ∃ next, prepare o p a file file (.advance id h) = some next ∧
      load o next = some (atHeight id h (min h (k+1))) := by
  obtain ⟨next,ran,got⟩ := RelayRestart.restart_progress (p := p) (a := a) lo hi le loaded
    [(.afterDirectorySync,.process)]
  cases ready : prepare o p a file file (.advance id h) with
  | none =>
    simp [RelayRestart.visits,RelayRestart.visit,ready] at ran
  | some candidate =>
    simp [RelayRestart.visits,RelayRestart.visit,ready,RelayRestart.reconcile,RelayRestart.atCut,
      RelayRestart.published] at ran
    subst next
    exact ⟨candidate,rfl,by simpa [RelayRestart.retained,RelayRestart.published] using got⟩

private theorem counter_bounds {h s} (b : HeightBounds h s) (e : WalkEvent) :
    HeightBounds h (counter h s e) := by
  obtain ⟨dv,one,mx⟩ := b
  cases e with
  | pause => exact ⟨dv,one,mx⟩
  | inventory => simp [counter,closed,HeightBounds,mx]
  | power keep =>
    cases keep <;> simp only [counter,HeightBounds,closed] <;> omega
  | service sync =>
    cases sync <;> simp only [counter,rename,HeightBounds,Bool.false_eq_true, ↓reduceIte] <;> omega

private theorem tracking_step {o p a id h s k} (lo : 2 ≤ h) (hi : h < 2^64)
    (bound : HeightBounds h k) (tracking : Tracks o id h s k) (e : WalkEvent) :
    Tracks o id h (handle o p a s (request id h s e)) (counter h k e) := by
  obtain ⟨floor,seen⟩ := tracking
  cases e with
  | pause => exact ⟨floor,seen⟩
  | inventory => exact ⟨seen,seen⟩
  | power keep => cases keep <;> exact ⟨floor,by first | exact floor | exact seen⟩
  | service sync =>
    obtain ⟨next,ok,got⟩ := advanced (p := p) (a := a) lo hi bound.2.2 seen
    cases sync <;> simp [Tracks,request,handle,counter,ok,rename,got,seen]

/-- The exact two authenticated heights on every visit, including rollback of a
previously observed but still unsynced rename. Across identity-preserving services at a
stable locator, rollback loses at most one authenticated block and never changes identity. -/
theorem exact_frontiers {o p a id h s k} (lo : 2 ≤ h) (hi : h < 2^64)
    (floor : load o s.durable = some (atHeight id h k.durable))
    (seen : load o s.visible = some (atHeight id h k.visible))
    (ordered : k.durable ≤ k.visible) (one : k.visible ≤ k.durable+1) (upper : k.visible ≤ h)
    (events : List WalkEvent) :
    let t := walk o p a id h s events
    let n := counters h k events
    load o t.durable = some (atHeight id h n.durable) ∧
    load o t.visible = some (atHeight id h n.visible) ∧
    n.durable ≤ n.visible ∧ n.visible ≤ n.durable+1 ∧ n.visible ≤ h := by
  induction events generalizing k s with
  | nil => exact ⟨floor,seen,ordered,one,upper⟩
  | cons e es ih =>
    have b : HeightBounds h k := ⟨ordered,one,upper⟩
    obtain ⟨left,right⟩ := tracking_step (p := p) (a := a) lo hi b ⟨floor,seen⟩ e
    obtain ⟨dv,gap,mx⟩ := counter_bounds b e
    exact ih left right dv gap mx

private def credited : WalkEvent → Nat
  | .service true => 1
  | _ => 0

/-- Only a fully serviced, synced visit is counted for the general lower bound.
Consecutive unsynced visits may produce additional durable progress through inventory. -/
def credits (events : List WalkEvent) := (events.map credited).sum

private theorem count_lower {h s} (bound : HeightBounds h s) (events : List WalkEvent) :
    min h (s.durable+credits events) ≤ (counters h s events).durable := by
  induction events generalizing s with
  | nil =>
    simpa [credits,counters] using Nat.min_le_right h s.durable
  | cons e es ih =>
    have after := ih (counter_bounds bound e)
    have dv := bound.1
    simp only [credits,List.map_cons,List.sum_cons] at *
    change _ ≤ (counters h (counter h s e) es).durable
    cases e with
    | pause | inventory =>
      simp only [counter,closed,credited] at *
      omega
    | power keep =>
      cases keep <;> simp only [counter,closed,credited] at * <;> omega
    | service sync =>
      cases sync <;>
        simp only [counter,rename,credited,Bool.false_eq_true, ↓reduceIte] at * <;> omega

/-- A sufficient number of completed publication services produces a *durable* applied
receipt, including at every later prefix with sufficient credit. A stable true locator,
available proofs, the original slot and successful syncs are required. -/
theorem durable_ready {o p a id h file start} (lo : 2 ≤ h) (hi : h < 2^64)
    (le : start ≤ h) (loaded : load o file = some (atHeight id h start))
    (events : List WalkEvent) (enough : h ≤ start+credits events)
    (applied : RelayDelivery.evidence p a h id = some true) (ordinal : Nat) :
    let t := walk o p a id h (closed file) events
    load o t.durable = some (.carrier id ⟨h,h⟩) ∧ load o t.visible = some (.carrier id ⟨h,h⟩) ∧
    RelayDelivery.AtReceipt p a {RelayDelivery.selected id ordinal with cursor := ⟨h,h⟩} true := by
  let k := closed start
  have bound : HeightBounds h k := ⟨Nat.le_refl _,by simp [k,closed],le⟩
  have ⟨floor,seen,dv,_,mx⟩ := exact_frontiers (p := p) (a := a) (s := closed file) (k := k)
    lo hi loaded loaded bound.1 bound.2.1 bound.2.2 events
  have low := count_lower bound events
  change min h (start+credits events) ≤ _ at low
  have d : (counters h k events).durable=h := by omega
  have v : (counters h k events).visible=h := by omega
  simp only [d,v,atHeight,if_neg (by omega : h ≠ 0)] at floor seen
  exact ⟨floor,seen,lo,rfl,applied⟩

/-- Successive renames need no *post-rename* acknowledgements if each next
inventory succeeds and a final inventory syncs the last visible mapping. -/
private theorem unsynced_then_inventory (h : Nat) (s : Store Nat) (upper : s.visible ≤ h) (n : Nat) :
    counters h s (List.replicate n (.service false) ++ [.inventory]) =
      closed (min h (s.visible + n)) := by
  induction n generalizing s with
  | zero => simp [counters,counter,Nat.min_eq_right upper]
  | succ n ih =>
    simp only [List.replicate_succ,List.cons_append]
    change counters h (rename s (min h (s.visible+1)) false) _ = _
    rw [ih (rename s (min h (s.visible+1)) false) (Nat.min_le_left ..)]
    congr 1
    change min h (min h (s.visible+1)+n) = min h (s.visible+(n+1))
    omega

theorem durable_without_write_ack {o p a id h file k} (lo : 2 ≤ h) (hi : h < 2^64)
    (le : k ≤ h) (loaded : load o file = some (atHeight id h k)) (n : Nat) :
    let t := walk o p a id h (closed file) (List.replicate n (.service false) ++ [.inventory])
    load o t.durable = some (atHeight id h (min h (k+n))) ∧
    load o t.visible = some (atHeight id h (min h (k+n))) := by
  obtain ⟨floor,seen,_⟩ := exact_frontiers (p := p) (a := a) (s := closed file) (k := closed k)
    lo hi loaded loaded (Nat.le_refl _) (by simp [closed]) le (List.replicate n (.service false) ++ [.inventory])
  rw [unsynced_then_inventory h (closed k) le n] at floor seen
  exact ⟨floor,seen⟩

/-- Prefix of an infinite schedule. -/
def visitsThrough (schedule : Nat → WalkEvent) : Nat → List WalkEvent
  | 0 => []
  | n+1 => visitsThrough schedule n ++ [schedule n]

/-- A successful inventory sync is also the first part of another publication attempt. -/
def syncsInventory : WalkEvent → Prop
  | .inventory | .service _ => True
  | _ => False

/-- Either the write's own directory sync completes, or a later inventory persists its
rename. A process restart, delay, or power recovery retaining the visible mapping may
intervene. The window predicates mention only observed events, independent of height. -/
def progressWindow (schedule : Nat → WalkEvent) (u : Nat) : Prop :=
  schedule u = .service true ∨
  (schedule u = .service false ∧ ∃ v, u < v ∧ syncsInventory (schedule v) ∧
    ∀ i, u < i → i < v → schedule i ≠ .power false)

/-- A standalone inventory or the next interrupted publication can immediately
persist the preceding rename. No intervening post-rename acknowledgement is required. -/
theorem consecutive_window {s : Nat → WalkEvent} {u : Nat} (renameOnly : s u = .service false)
    (next : syncsInventory (s (u+1))) : progressWindow s u :=
  Or.inr ⟨renameOnly,u+1,by omega,next,by intro i before after; omega⟩

/-- This fair schedule contains only interrupted post-rename syncs and no acknowledged writes. -/
theorem unacknowledged_schedule_fair :
    let s := fun _ : Nat => WalkEvent.service false
    (∀ t, ∃ u ≥ t, progressWindow s u) ∧ (∀ i, s i ≠ .service true) := by
  exact ⟨fun t => ⟨t,Nat.le_refl _,consecutive_window rfl trivial⟩,fun _ => by change WalkEvent.service false ≠ .service true; decide⟩

private def heights (h start : Nat) (s : Nat → WalkEvent) (n : Nat) :=
  counters h (closed start) (visitsThrough s n)

private theorem heights_step (h k : Nat) (s : Nat → WalkEvent) (i : Nat) :
    heights h k s (i+1) = counter h (heights h k s i) (s i) := by
  simp [heights,counters,visitsThrough]

private theorem heights_bounded {h k : Nat} (le : k ≤ h) (s : Nat → WalkEvent) (i : Nat) :
    HeightBounds h (heights h k s i) := by
  induction i with
  | zero => exact ⟨Nat.le_refl _,Nat.le_succ _,le⟩
  | succ i ih => rw [heights_step]; exact counter_bounds ih _

private theorem durable_mono {h k : Nat} (le : k ≤ h) (s : Nat → WalkEvent) {i j : Nat} (ij : i ≤ j) :
    (heights h k s i).durable ≤ (heights h k s j).durable := by
  induction ij with
  | refl => exact Nat.le_refl _
  | step ij ih =>
    rename_i j
    have ⟨dv,_,mx⟩ := heights_bounded le s j
    rw [heights_step]
    cases e : s j with
    | pause | inventory => simp only [counter,closed]; omega
    | power keep => cases keep <;> exact ih
    | service sync => cases sync <;> simp [counter,rename] <;> omega

private theorem visible_mono {h k : Nat} (le : k ≤ h) (s : Nat → WalkEvent) {i j : Nat} (ij : i ≤ j)
    (retained : ∀ q, i ≤ q → q < j → s q ≠ .power false) :
    (heights h k s i).visible ≤ (heights h k s j).visible := by
  induction ij with
  | refl => exact Nat.le_refl _
  | step ij ih =>
    rename_i j
    have kept := ih (fun q l r => retained q l (by omega))
    have safe := retained j ij (by omega)
    have mx := (heights_bounded le s j).2.2
    rw [heights_step]
    cases e : s j with
    | pause | inventory => exact kept
    | power keep => cases keep <;> first | exact False.elim (safe e) | exact kept
    | service sync => cases sync <;> simp [counter,rename] <;> omega

private theorem window_gain {h k : Nat} (le : k ≤ h) (s : Nat → WalkEvent) {u : Nat}
    (window : progressWindow s u) :
    ∃ t > u, min h ((heights h k s u).durable+1) ≤ (heights h k s t).durable := by
  obtain ⟨dv,_,mx⟩ := heights_bounded le s u
  rcases window with own | ⟨renamed, v, later, barrier, survives⟩
  · refine ⟨u+1, by omega, ?_⟩
    rw [heights_step, own]
    change min h (_+1) ≤ min h (_+1)
    omega
  · have kept := visible_mono le s (i := u+1) (j := v) (by omega)
      (fun i li ri => survives i (by omega) ri)
    rw [heights_step,renamed] at kept
    change min h ((heights h k s u).visible+1) ≤ (heights h k s v).visible at kept
    refine ⟨v+1,by omega,?_⟩
    rw [heights_step]
    cases e : s v with
    | pause | power => simp [e,syncsInventory] at barrier
    | inventory => change _ ≤ (heights h k s v).visible; omega
    | service sync =>
      cases sync <;> simp [counter,rename] <;>
        have upper := (heights_bounded le s v).2.2 <;> omega

/-- Infinitely many externally observed progress windows suffice to reach a durable
original receipt. Choosing a new window after the preceding one closes avoids double
counting during arbitrarily many intervening refusals, crashes and power rollbacks. -/
theorem fair_durable_windows {o p a id h file start} (lo : 2 ≤ h) (hi : h < 2^64)
    (le : start ≤ h) (loaded : load o file = some (atHeight id h start))
    (schedule : Nat → WalkEvent) (fair : ∀ t, ∃ u ≥ t, progressWindow schedule u)
    (applied : RelayDelivery.evidence p a h id = some true) (ordinal : Nat) :
    ∃ n, ∀ j ≥ n, let t := walk o p a id h (closed file) (visitsThrough schedule j)
      load o t.durable = some (.carrier id ⟨h,h⟩) ∧ load o t.visible = some (.carrier id ⟨h,h⟩) ∧
      RelayDelivery.AtReceipt p a {RelayDelivery.selected id ordinal with cursor := ⟨h,h⟩} true := by
  have enough (n : Nat) : ∃ t, min h (start+n) ≤ (heights h start schedule t).durable := by
    induction n with
    | zero => exact ⟨0,by change min h (start+0) ≤ start; omega⟩
    | succ n ih =>
      obtain ⟨t,already⟩ := ih
      obtain ⟨u,later,window⟩ := fair t
      have before := durable_mono le schedule later
      obtain ⟨v,_,gained⟩ := window_gain le schedule window
      exact ⟨v,by omega⟩
  obtain ⟨t,ready⟩ := enough (h-start)
  refine ⟨t, fun j after => ?_⟩
  have kept := durable_mono le schedule after
  obtain ⟨floor,seen,dv,_,mx⟩ := exact_frontiers (p := p) (a := a) (s := closed file) (k := closed start)
    lo hi loaded loaded (Nat.le_refl _) (by simp [closed]) le (visitsThrough schedule j)
  unfold heights at ready kept
  have stable : (counters h (closed start) (visitsThrough schedule j)).durable = h := by omega
  have visible : (counters h (closed start) (visitsThrough schedule j)).visible = h := by omega
  simp only [stable,visible,atHeight,if_neg (by omega : h ≠ 0)] at floor seen
  exact ⟨floor,seen,lo,rfl,applied⟩

/-- A single fully synced service is the one-event progress window. -/
theorem fair_durable_endpoint {o p a id h file start} (lo : 2 ≤ h) (hi : h < 2^64)
    (le : start ≤ h) (loaded : load o file = some (atHeight id h start))
    (schedule : Nat → WalkEvent) (fair : ∀ t, ∃ u ≥ t, schedule u = .service true)
    (applied : RelayDelivery.evidence p a h id = some true) (ordinal : Nat) :
    ∃ n, ∀ j ≥ n, let t := walk o p a id h (closed file) (visitsThrough schedule j)
      load o t.durable = some (.carrier id ⟨h,h⟩) ∧ load o t.visible = some (.carrier id ⟨h,h⟩) ∧
      RelayDelivery.AtReceipt p a {RelayDelivery.selected id ordinal with cursor := ⟨h,h⟩} true := by
  apply fair_durable_windows lo hi le loaded schedule _ applied ordinal
  intro t
  obtain ⟨u,later,own⟩ := fair t
  exact ⟨u,later,Or.inl own⟩

/-- A stream of unsynced renames interspersed with power rollbacks can make the
same block visible repeatedly while restoring the old prefix on each cycle. -/
theorem visible_only_cycles {h k : Nat} (cycles : Nat) :
    counters h (closed k) ((List.replicate cycles [.service false,.power true,.power false]).flatten) =
      closed k := by
  induction cycles with
  | zero => rfl
  | succ n ih =>
    simpa only [List.replicate_succ,List.flatten_cons,List.cons_append,List.nil_append] using ih

end Amx.RelayHistory
