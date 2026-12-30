import Sumeragi.Finality

/-! Public lane certification and global frontier progress (§§3–4 of
`specs/sumeragi_lanes.md`). Each consensus height has its own committee and
timed trace. The merge builder rotates its first lane by *global height*, not
consensus view. Global validity allows a proposer to omit an eligible merge.
Consequently the service assumption below concerns the origin of a winning
proposal, including a locked re-proposal.

Fresh proposals require an eligible global anchor. On a node with archived blocks,
`LaneExecutor::build` retries while the applied tip is below `first_anchor`. A queued input
alone does not establish the `Live.load` premise during that wait. The time to install the
archive boundary and apply the first current global block is outside this bound. -/

namespace Sumeragi.LaneLiveness

open Liveness (By)

/-- Inputs for a single height of a particular lane or of the global instance. -/
structure Height where
  committee : Committee
  live : Quorum committee
  rotation : Rotation committee
  online : Nat → Prop
  work : Nat → Prop
  clock : Liveness.Clock
  budget : Liveness.Budget
  trace : Liveness.Trace
  history : History committee
  entryTime : Nat
  entryView : Nat

/-- Post-GST scheduling, work, authentication and signer obligations at that height. -/
structure Live (h : Height) : Prop where
  rules : HonestRules h.history
  execution : Liveness.Run h.live h.online h.rotation.leader h.work h.clock h.budget h.trace
  observations : Observations h.history h.trace h.online
  entry : h.trace h.entryTime (.enter h.entryView)
  load : ∀ v, h.budget.depth ≤ v → h.rotation.leader v ∈ h.live → h.work v

def Height.deadline (h : Height) : Nat :=
  h.entryTime + (h.budget.depth - h.entryView + h.committee.f) * h.budget.nextBy +
    h.budget.decisionBy + h.budget.status + h.budget.localWork

/-- Every online honest member installs this certified value before its local height bound. -/
def Installed (h : Height) (x : Value) : Prop :=
  ∀ p, h.online p → ∃ v, By h.trace h.deadline (.committed p v x)

theorem certifiedHeight {h : Height} (service : Live h) : ∃ x, Installed h x :=
  boundedFinality service.rules h.rotation service.execution service.observations
    service.entry service.load

/-- Distance from the committed frontier allowed for fresh lane work. -/
def freshLead (freshness width : Nat) : Nat :=
  min 64 (max 1 (freshness / width))

/-- One frame can always advance. A fresh selection cannot outrun the recovered window. -/
theorem freshLeadBounds (freshness width : Nat) :
    1 ≤ freshLead freshness width ∧ freshLead freshness width ≤ 64 := by
  unfold freshLead
  omega

/-- When one rotation fits, the conditional frontier service bound for a new
frame fits its anchor lifetime. This does not assume an unconditional merge. -/
theorem freshLeadService {freshness width distance : Nat}
    (positive : 0 < width) (fits : width ≤ freshness)
    (allowed : distance ≤ freshLead freshness width) :
    distance * width ≤ freshness := by
  have one : 1 ≤ freshness / width := (Nat.le_div_iff_mul_le positive).mpr (by simpa using fits)
  unfold freshLead at allowed
  exact (Nat.le_div_iff_mul_le positive).mp (by omega)

/-- The Global request samples ordinary direct demand and verified ballots once.
A positive ballot partition keeps one more direct opportunity. The two hints
share the same slots, so only their maximum reduces the optional prefix. -/
def directReservation (ballots ordinary : Nat) : Nat :=
  max (if ballots = 0 then 0 else ballots + 1) ordinary

/-- The remaining target for optional positive frames after the first. -/
def freshCapacity (capacity demand : Nat) : Nat := capacity - demand

/-- Reserving ordinary work can never take slots back from the ballot partition. -/
theorem keepsBallotPartition (capacity ballots ordinary : Nat) :
    freshCapacity capacity (directReservation ballots ordinary) ≤
      freshCapacity capacity (directReservation ballots 0) := by
  unfold freshCapacity directReservation
  omega

/-- Length of the next contiguous prefix chosen by the per-lane inner loop of
`merge::propose`. The list ends at the readable certified tip, the first
absent frame or the build view's remaining frame allowance, whichever comes
first. Each cost is the frame's input slots (its fresh inputs or its executed
bytes in slots, whichever is larger), zero for a stale frame and for one that fits no
global block. A local storage error defers the whole build and supplies no completed
choice. The first positive cost has the whole capacity, even after stale
frames. Only subsequent positive costs must fit the smaller target. -/
def packed (capacity demand : Nat) : Nat → Nat → List Nat → Nat
  | 0, _, _ | _, _, [] => 0
  | limit + 1, used, cost :: rest =>
      if used + cost ≤ capacity ∧ (used = 0 ∨ cost = 0 ∨ used + cost ≤ freshCapacity capacity demand)
      then 1 + packed capacity demand limit (used + cost) rest else 0

/-- First slot in the Rust active-list rotation (the list ordering and identity
of its pinned incarnations must stay fixed throughout the window). -/
def First (base lanes slot offset : Nat) : Prop := (base + offset) % lanes = slot

/-- Each slot gets first access to the whole capacity once in every consecutive
group of `lanes` global heights, regardless of the starting height. -/
theorem firstWithinRotation (base offset : Nat) {lanes slot : Nat} (index : slot < lanes) :
    ∃ k < lanes, First base lanes slot (offset + k) := by
  let start := base + offset
  let s := start % lanes
  have hs : s < lanes := Nat.mod_lt _ (by omega)
  let k := if s ≤ slot then slot - s else lanes - s + slot
  have hk : k < lanes := by dsimp [k]; split <;> omega
  refine ⟨k, hk, ?_⟩
  unfold First
  rw [← Nat.add_assoc, Nat.add_mod_eq_ite, Nat.mod_eq_of_lt hk]
  change (if lanes ≤ s + k then s + k - lanes else s + k) = slot
  dsimp [k]
  split <;> split <;> omega

/-- Provenance of the target lane's reference in a global value. A rotated
build supplies the already charged slots and its request's total direct reservation.
Other valid proposals may reference any admissible prefix, including the empty one. -/
inductive Selection where
  | rotated (usedBefore demand : Nat) (costs : List Nat)
  | other (count : Nat)

def Selection.count (limit capacity : Nat) (first : Bool) : Selection → Nat
  | .rotated used demand costs => packed capacity demand limit (if first then 0 else used) costs
  | .other n => n

/-- Observations of one target incarnation in consecutive global heights.
`frontier k` is the applied native height before global block `base + k`;
`selection k x` describes the merge section of global value `x` for that lane.
The projection from hashes to checked proposal bodies and source reads is a
refinement interface. Heights and counts model the unsaturated range. -/
structure Window where
  base : Nat
  lanes : Nat
  slot : Fin lanes
  /-- The fixed incarnation's trace at each native height. -/
  native : Nat → Height
  /-- Global trace indexed by offset from `base`. -/
  core : Nat → Height
  frontier : Nat → Nat
  selection : Nat → Value → Selection
  /-- The parent policy's positive per-lane cap. The view also limits the cost list. -/
  maxMerge : Nat → Nat
  capacity : Nat → Nat

def Window.count (w : Window) (k : Nat) (x : Value) : Nat :=
  (w.selection k x).count (w.maxMerge k) (w.capacity k)
    (decide ((w.base + k) % w.lanes = w.slot.val))

/-- A finite segment of global consensus, application and proposer service.
Application is conditional on an actual local commit event. If the lane is
still behind on its first turn, the committed value must originate from the
rotated builder. Neither honest voting nor `Live` enforces that proposer policy. -/
structure Served (w : Window) (target steps : Nat) : Prop where
  consensus : ∀ k < steps, Live (w.core k)
  applied : ∀ k < steps, ∀ {p t v x}, (w.core k).online p →
    (w.core k).trace t (.committed p v x) → w.frontier (k+1) = w.frontier k + w.count k x
  fairOrigin : ∀ k < steps, First w.base w.lanes w.slot.val k → w.frontier k < target →
    ∀ {x}, Installed (w.core k) x → ∃ used demand costs, w.selection k x = .rotated used demand costs
  positiveLimit : ∀ k < steps, 0 < w.maxMerge k

/-- The next original certified frame is readable and fits the whole input-slot
budget at each needed first-slot build. The list may stop immediately after
that frame. Other slots, absent tips, and failed original reads give no such
guarantee. This availability obligation includes physical store publication
and sync at the originating proposer. -/
def ReadableThrough (w : Window) (target steps : Nat) : Prop :=
  ∀ k < steps, First w.base w.lanes w.slot.val k → w.frontier k < target →
    ∀ {x used demand costs}, Installed (w.core k) x → w.selection k x = .rotated used demand costs →
      ∃ cost rest, costs = cost :: rest ∧ cost ≤ w.capacity k

private theorem advance {w : Window} {target steps} (service : Served w target steps)
    {k} (hk : k < steps) :
    ∃ x, Installed (w.core k) x ∧ w.frontier (k+1) = w.frontier k + w.count k x := by
  obtain ⟨x, done⟩ := certifiedHeight (service.consensus k hk)
  obtain ⟨p, hp, _⟩ := (w.core k).live.honestSigner
  have online := (service.consensus k hk).execution.running p hp
  obtain ⟨v, t, _, event⟩ := done p online
  exact ⟨x, done, service.applied k hk online event⟩

private theorem grows {w : Window} {target steps} (service : Served w target steps)
    {i j : Nat} (le : i ≤ j) (within : j ≤ steps) : w.frontier i ≤ w.frontier j := by
  induction j with
  | zero =>
    have : i = 0 := by omega
    subst i
    exact Nat.le_refl _
  | succ j ih =>
    by_cases same : i = j + 1
    · rw [same]
      exact Nat.le_refl _
    · obtain ⟨_, _, next⟩ := advance service (k := j) (by omega)
      exact Nat.le_trans (ih (by omega) (by omega)) (by omega)

/-- The first lane with a readable fitting head reserves at least that head
when the winning global value comes from the rotated builder. -/
theorem firstTurnAdvances {w : Window} {target steps k} (service : Served w target steps)
    (reads : ReadableThrough w target steps) (hk : k < steps)
    (first : First w.base w.lanes w.slot.val k) (pending : w.frontier k < target) :
    w.frontier k < w.frontier (k+1) := by
  obtain ⟨x, done, update⟩ := advance service hk
  obtain ⟨used, demand, costs, origin⟩ := service.fairOrigin k hk first pending done
  obtain ⟨cost, rest, head, fits⟩ := reads k hk first pending done origin
  have limit := service.positiveLimit k hk
  have nonempty : 0 < w.count k x := by
    have turn : (w.base + k) % w.lanes = w.slot.val := first
    cases hl : w.maxMerge k with
    | zero => omega
    | succ n => simp [Window.count, origin, Selection.count, turn, head, hl, packed, fits] <;> omega
  omega

/-- One whole rotation consumes at least the next native height, unless the
target was already reached. Other lanes can consume all capacity on their turns. -/
theorem rotationProgress {w : Window} {target steps} (service : Served w target steps)
    (reads : ReadableThrough w target steps) (offset : Nat) (within : offset + w.lanes ≤ steps) :
    min target (w.frontier offset + 1) ≤ w.frontier (offset + w.lanes) := by
  obtain ⟨j, short, first⟩ := firstWithinRotation w.base offset w.slot.isLt
  let k := offset + j
  have hk : k < steps := by dsimp [k]; omega
  have before := grows service (i := offset) (j := k) (by dsimp [k]; omega) (by omega)
  have after := grows service (i := k+1) (j := offset + w.lanes) (by dsimp [k]; omega) within
  by_cases reached : target ≤ w.frontier k
  · have next := grows service (i := k) (j := k+1) (by omega) (by omega)
    omega
  · have next := firstTurnAdvances service reads hk first (by omega)
    omega

/-- Starting `gap` certified native heights behind needs at most `gap * lanes`
global commits under the finite service obligations. There is no work or
fairness assumption after that horizon. -/
theorem frontierBy {w : Window} (target : Nat)
    (service : Served w target ((target - w.frontier 0) * w.lanes))
    (reads : ReadableThrough w target ((target - w.frontier 0) * w.lanes)) :
    target ≤ w.frontier ((target - w.frontier 0) * w.lanes) := by
  let gap := target - w.frontier 0
  have cycles (n : Nat) (hn : n ≤ gap) :
      min target (w.frontier 0 + n) ≤ w.frontier (n * w.lanes) := by
    induction n with
    | zero => simpa using Nat.min_le_right target (w.frontier 0)
    | succ n ih =>
      have prev := ih (by omega)
      have bound := Nat.mul_le_mul_right w.lanes hn
      rw [Nat.succ_mul] at bound ⊢
      have next := rotationProgress service reads (n * w.lanes) bound
      omega
  have finished := cycles gap (Nat.le_refl _)
  dsimp [gap] at *
  omega

/-- Compose the live native-height trace with global consensus. The physical
handoff transports the certified value's contiguous native prefix to the
original builders for this *subsequent* global window. This is a bound in
global heights from that handoff, not a wall-clock bound for store sync. -/
theorem certifiedLaneMerged {w : Window} (target : Nat)
    (native : Live (w.native target)) (global : Served w target ((target - w.frontier 0) * w.lanes))
    (handoff : ∀ x, Installed (w.native target) x →
      ReadableThrough w target ((target - w.frontier 0) * w.lanes)) :
    ∃ x, Installed (w.native target) x ∧ target ≤ w.frontier ((target - w.frontier 0) * w.lanes) := by
  obtain ⟨x, installed⟩ := certifiedHeight native
  exact ⟨x, installed, frontierBy target global (handoff x installed)⟩

/-- A cost above the hard budget would stop the prefix. The Rust projection
maps a frame that fits no global block to zero before this check. -/
theorem oversizedHead (capacity demand limit cost : Nat) (rest : List Nat) (large : capacity < cost) :
    packed capacity demand (limit+1) 0 (cost :: rest) = 0 := by
  simp [packed, Nat.not_le_of_gt large]

/-- A stale frame has no input cost, so a rotated builder can advance through it
even with zero room. The frontier theorem alone says nothing about its inputs. -/
theorem staleHead (capacity demand limit used : Nat) (rest : List Nat) (fits : used ≤ capacity) :
    0 < packed capacity demand (limit+1) used (0 :: rest) := by simp [packed, fits] <;> omega

/-- A fitting first frame and its stale successor both advance, even if the
first alone costs more than the fresh target. The stale frame costs no slots. -/
theorem firstThenStale {capacity cost : Nat} (demand limit : Nat) (rest : List Nat)
    (fits : cost ≤ capacity) :
    packed capacity demand (limit+2) 0 (cost :: 0 :: rest) =
      2 + packed capacity demand limit cost rest := by
  simp [packed, fits] <;> omega

/-- A reservation can stop a positive successor, even one that fits the full budget. -/
theorem reservationStopsSuccessor {capacity demand used cost : Nat} (limit : Nat) (rest : List Nat)
    (prior : 0 < used) (positive : 0 < cost) (beyond : freshCapacity capacity demand < used + cost) :
    packed capacity demand (limit+1) used (cost :: rest) = 0 := by
  simp [packed, Nat.ne_of_gt prior, Nat.ne_of_gt positive, Nat.not_le_of_gt beyond]

/-- A discretionary proposal may legally make no progress even on the target
lane's first turn. Repeating this choice witnesses the need for fair origin. -/
theorem omittedOnEveryTurn (limit capacity : Nat) (turn : Bool) :
    Selection.count limit capacity turn (.other 0) = 0 := rfl

end Sumeragi.LaneLiveness
