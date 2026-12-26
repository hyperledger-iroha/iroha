import Sumeragi.ChainGrowth
import Sumeragi.FourValidatorExample

/-! A concrete post-GST trace. View zero's leader is silent. Three validators
exchange timeouts before starting view one, then exchange both rounds of votes. -/
namespace Sumeragi.Liveness.Witness

open FourValidatorExample

private def rotation : Rotation committee where
  active := [3, 0, 1, 2]
  unique := by decide
  subset := by intro i hi; simp [committee] at *; omega
  retained := by decide
  firstSlot := 0

private def clock : Clock where
  levelCap _ := 1
  start _ := 0
  timeoutAt _ level := 25 * (level+1)

private def budget : Budget where
  depth := 1
  anchorSpread := 0
  build := 1
  execution := 2
  maxTimeout := 50
  tick := 1
  localWork := 1
  wire := 1
  status := 2

private def block : Value := ⟨17, 29⟩
private def online (p : Nat) := p < 3
private def work (_ : Nat) := True

private def stamp : Event → Nat
  | .enter v => 29 * v
  | .sendTimeout .. => 25
  | .receiveTimeout .. => 26
  | .tc .. => 27
  | .proposal .. => 30
  | .ready .. => 32
  | .broadcastStage .. => 55
  | .sendVote .prepare .. => 56
  | .receiveVote .prepare .. => 57
  | .qc .prepare .. => 58
  | .sendVote .commit .. => 59
  | .receiveVote .commit .. => 60
  | .qc .commit .. => 61
  | .committed .. => 62

private def enabled : Event → Prop
  | .enter v => v ≤ 1
  | .sendTimeout p v | .tc p v => p < 3 ∧ v = 0
  | .receiveTimeout j p v => j < 3 ∧ p < 3 ∧ v = 0
  | .proposal v x => v = 1 ∧ x = block
  | .ready p v x | .sendVote _ p v x | .qc _ p v x | .committed p v x =>
      p < 3 ∧ v = 1 ∧ x = block
  | .broadcastStage p v => p < 3 ∧ v = 1
  | .receiveVote _ j p v x => j < 3 ∧ p < 3 ∧ v = 1 ∧ x = block

private def trace (t : Nat) (e : Event) := t = stamp e ∧ enabled e

private theorem byStamp {t : Nat} {e : Event} :
    By trace t e ↔ stamp e ≤ t ∧ enabled e := by
  constructor
  · rintro ⟨_, bound, rfl, occurs⟩
    exact ⟨bound, occurs⟩
  · rintro ⟨bound, occurs⟩
    exact ⟨_, bound, rfl, occurs⟩

private theorem decidedAt (t : Nat) (after : 61 ≤ t) : Decided trace online t :=
  ⟨0, 1, block, (by decide : 0 < 3), byStamp.mpr ⟨after, (by decide : 0 < 3), rfl, rfl⟩⟩

private theorem honestTurn {v : Nat} (hv : v ≤ 1) (live : rotation.leader v ∈ quorum) :
    v = 1 := by
  by_cases h : v = 0
  · subst v
    exact False.elim ((show ¬ rotation.leader 0 < 3 by decide) (participating.mp live))
  · omega

private theorem run : Run quorum online rotation.leader work clock budget trace where
  honest p hp := by
    change p < 3 at hp
    constructor
    · simp [committee]; omega
    · simp [Committee.Honest, committee]; omega
  running _ := participating.mp
  capReached _ _ := Nat.le_refl 1
  capUpper _ _ := Nat.le_refl 50
  fits _ _ := (by decide : 32 < 50)
  timeout := by
    intro s v entered pending _ p hp
    obtain ⟨rfl, hv⟩ := entered
    have live := participating.mp hp
    by_cases h : v = 0
    · subst v
      exact byStamp.mpr ⟨(by decide : 25 ≤ 52), live, rfl⟩
    · have : v = 1 := by change v ≤ 1 at hv; omega
      subst v
      exact False.elim (pending (decidedAt _ (by decide)))
  timeoutDelivery := by
    intro p j v t _ hj sent
    have h := byStamp.mp sent
    exact byStamp.mpr ⟨Nat.add_le_add_right h.1 1, participating.mp hj, h.2⟩
  timeoutPool := by
    intro s j v t _ _ _ hj all
    have h := byStamp.mp (all j hj)
    exact byStamp.mpr ⟨Nat.add_le_add_right h.1 1, h.2.1, h.2.2.2⟩
  synchronize := by
    intro s j v t _ _ _ _ tc
    obtain ⟨bound, _, hv⟩ := byStamp.mp tc
    subst v
    exact byStamp.mpr ⟨Nat.add_le_add_right bound 2, Nat.le_refl 1⟩
  propose := by
    intro s v entered eligible _ _ _
    obtain ⟨rfl, hv⟩ := entered
    have := honestTurn hv eligible
    subst v
    exact ⟨block, byStamp.mpr ⟨by decide, rfl, rfl⟩⟩
  execute := by
    intro s p v x t _ hp proposal _ _
    have h := byStamp.mp proposal
    exact byStamp.mpr ⟨Nat.add_le_add_right h.1 2, participating.mp hp, h.2⟩
  stage := by
    intro p s v hp eligible _ entered _ _
    obtain ⟨rfl, hv⟩ := entered
    have := honestTurn hv eligible
    subst v
    exact byStamp.mpr ⟨by simp [stamp, clock, Clock.timeout, budget], participating.mp hp, rfl⟩
  prepare := by
    intro s p v x t _ _ _ ready stage _
    have h := byStamp.mp ready
    have hs := byStamp.mp stage
    exact Or.inl (byStamp.mpr ⟨Nat.add_le_add_right hs.1 1, h.2⟩)
  deliverVote := by
    intro phase p j v x t _ hj sent
    have h := byStamp.mp sent
    cases phase <;> exact byStamp.mpr ⟨Nat.add_le_add_right h.1 1, participating.mp hj, h.2⟩
  aggregate := by
    intro s phase j v x t _ _ _ hj all
    have h := byStamp.mp (all j hj)
    cases phase <;> exact byStamp.mpr ⟨Nat.add_le_add_right h.1 1, h.2.2⟩
  relayLock := by
    intro s p j v x t _ _ _ hj _ qc _
    have h := byStamp.mp qc
    exact byStamp.mpr ⟨Nat.le_trans h.1 (Nat.le_add_right ..), participating.mp hj, h.2.2⟩
  commitVote := by
    intro s p v x t _ _ _ _ qc _
    have h := byStamp.mp qc
    exact byStamp.mpr ⟨Nat.add_le_add_right h.1 1, h.2⟩
  relayCommit := by
    intro p j v x t _ hj qc
    have h := byStamp.mp qc
    exact Or.inl (byStamp.mpr ⟨Nat.le_trans h.1 (Nat.le_add_right ..), hj, h.2.2⟩)
  applyQC := by
    intro j v x t _ qc
    have h := byStamp.mp qc
    exact ⟨v, x, byStamp.mpr ⟨Nat.add_le_add_right h.1 1, h.2⟩⟩

/-- Original signatures at this height in per-signer order. The view-zero
timeout precedes execution of the fresh view-one proposal. -/
private def keyEvent : Nat → Sumeragi.Event
  | 0 => .timeout 0 none
  | 1 => .prepare 1 block
  | 2 => .learn 1 block
  | 3 => .commit 1 block
  | _ => .idle

private def history : History committee where
  events p i := if p < 3 then keyEvent i else .idle

private theorem projectedEvent {p : Nat} (hp : p ∈ quorum) (i : Nat) :
    history.events p i = keyEvent i := by simp [history, participating.mp hp]

private theorem certificate (i : Nat) : Certified history (keyEvent i) :=
  ⟨quorum, fun _ hp => ⟨i, projectedEvent hp i⟩⟩

private def timeoutCert : TimeoutCert history 0 where
  signers := quorum
  reported _ := none
  high := none
  signed _ hp := ⟨0, projectedEvent hp 0⟩
  bounded _ _ := Nat.zero_le _
  upper _ _ := Nat.le_refl _
  attained := ⟨0, participating.mpr (by decide), rfl⟩
  checked := by simp

private theorem honestRules : HonestRules history where
  signing p _ := by
    intro i
    by_cases hp : p < 3
    · simp only [history, hp, if_true]
      match i with
      | 0 | 1 | 2 | 3 | _+4 =>
        simp [keyEvent, Signer.before, Signer.Allowed, Signer.update, Signer.rank]
    · simp [history, hp, Signer.Allowed]
  learned p _ i v x learned := by
    by_cases hp : p < 3
    · simp only [history, hp, if_true] at learned
      match i with
      | 0 | 1 | 2 | 3 | _+4 =>
        simp [keyEvent] at learned
        all_goals obtain ⟨rfl, rfl⟩ := learned
        all_goals exact certificate 1
    · simp [history, hp] at learned
  justified p _ i w x prep := by
    by_cases hp : p < 3
    · simp only [history, hp, if_true] at prep
      match i with
      | 0 | 1 | 2 | 3 | _+4 =>
        simp [keyEvent] at prep
        all_goals obtain ⟨rfl, rfl⟩ := prep
        all_goals exact ⟨timeoutCert, by simp [timeoutCert]⟩
    · simp [history, hp] at prep

private theorem observations : Observations history trace online where
  verify := by
    rintro t p v x _ ⟨_, _, rfl, rfl⟩
    exact certificate 3
  install := by
    rintro t p v x _ ⟨rfl, hp, rfl, rfl⟩
    exact byStamp.mpr ⟨(by decide : 61 ≤ 62), hp, rfl, rfl⟩

/-- Joint non-vacuity of the two protocol models. All live members install the
same certified value within the bound computed by the general finality theorem. -/
theorem commonBoundedCommit :
    ∃ x, ∀ p, online p → ∃ w, By trace
      ((budget.depth + committee.f) * budget.nextBy + budget.decisionBy +
        budget.status + budget.localWork) (.committed p w x) := by
  simpa using boundedFinality honestRules rotation run observations (s := 0) (v := 0)
    (show trace 0 (.enter 0) from ⟨rfl, (by decide : 0 ≤ 1)⟩)
    (fun _ _ _ => True.intro)

/-- A commitment occurs exactly at time 62, strictly after the Commit votes and
the local CommitQC at times 59 and 61, respectively. -/
theorem commitTime {p w t : Nat} {x : Value} : trace t (.committed p w x) ↔
    t = 62 ∧ p < 3 ∧ w = 1 ∧ x = block := Iff.rfl

/-- One member installs view one at time 29, and the others at time 30. -/
private def installTime (p : Nat) := if p = 0 then 29 else 30
private def sampled (p t : Nat) := if installTime p ≤ t then 1 else 0

private def viewStatus : Synchronization.Status (fun p => p ∈ quorum) 1 1 where
  holds p v t := v = 1 ∧ installTime p ≤ t
  sent p v t := v = 1 ∧ installTime p ≤ t
  received p v t := v = 1 ∧ installTime p ≤ t
  reached p v t := v = 1 ∧ installTime p ≤ t
  decided _ _ := False
  broadcast := by
    intro p v now _ held
    exact ⟨v, now, Nat.le_refl _, Nat.le_refl _, by omega, held⟩
  deliver := by
    rintro p w t _ ⟨rfl, arrived⟩ j _
    refine ⟨t+1, by omega, Nat.le_refl _, Or.inl ⟨rfl, ?_⟩⟩
    simp only [installTime] at *
    split at arrived <;> split <;> omega
  advance := by
    intro p v t _ received
    exact Or.inl ⟨v, Nat.le_refl _, received⟩

private def cutAt (start frontier : Nat) (byFirst : start ≤ 29)
    (bound : ∀ p, p ∈ quorum → sampled p start ≤ frontier) :
    Bootstrap.Cut quorum online budget trace start frontier 1 1 where
  view := sampled
  bounded := bound
  monotone := by
    intro p t u hp after le pending
    simp only [sampled]
    split <;> split <;> omega
  expire := by
    intro p t v hp after initial stillHere pending
    by_cases h : v = 0
    · rw [h]
      exact byStamp.mpr ⟨by change 25 ≤ t+52; omega, participating.mp hp, rfl⟩
    · have late : 29 ≤ t := by
        simp only [sampled, installTime] at initial
        split at initial <;> split at * <;> omega
      exact False.elim (pending (decidedAt _ (by change 61 ≤ t+57; omega)))
  collect := by
    intro j v t _ _ _ _ _ pool
    obtain ⟨h, _, _, hv⟩ := byStamp.mp (pool 0 (participating.mpr (by decide)))
    exact byStamp.mpr ⟨Nat.add_le_add_right h 1, participating.mp ‹j ∈ quorum›, hv⟩
  handleTC := by
    intro j v t _ _ tc _
    obtain ⟨h, _, rfl⟩ := byStamp.mp tc
    change 27 ≤ t at h
    change 1 ≤ sampled j (t+2+1)
    simp only [sampled, installTime]
    split <;> split <;> omega
  status := viewStatus
  custody := by
    intro p t hp _ high _
    have installed : installTime p ≤ t := by
      simp only [sampled] at high
      split at high <;> omega
    exact ⟨p, 1, hp, by simp [sampled, installed], rfl, installed⟩
  observed := by
    rintro p w t _ ⟨rfl, installed⟩
    simp [sampled, installed]
  decided := by
    intro p t _ impossible
    exact False.elim impossible
  markFirst := by
    intro p t hp after above earliest
    have installed : installTime p ≤ t := by
      simp only [sampled] at above
      split at above <;> omega
    have lower : 29 ≤ t := by
      simp only [installTime] at installed
      split at installed <;> omega
    have time : t = 29 := by
      by_cases late : 29 < t
      · have contradiction := earliest 0 (participating.mpr (by decide)) 29 byFirst late
        rw [show sampled 0 29 = 1 by decide, show sampled p t = 1 by simp [sampled, installed]] at contradiction
        omega
      · omega
    subst t
    simp only [sampled, installed, if_true]
    exact ⟨rfl, Nat.le_refl _⟩

/-- Before any commit, a complete TC exchange crosses the original view frontier. -/
theorem freshBeforeCommit : trace 29 (.enter 1) ∧ ¬ Decided trace online 29 ∧
    Nonempty (Bootstrap.Cut quorum online budget trace 0 0 1 1) := by
  refine ⟨⟨rfl, Nat.le_refl _⟩, ?_, ⟨cutAt 0 0 (by decide) ?_⟩⟩
  · rintro ⟨p, v, x, _, qc⟩
    have h := (byStamp.mp qc).1
    change 61 ≤ 29 at h
    omega
  · intro p _
    simp [sampled, installTime]
    split <;> decide

/-- At the cut at time 29, members zero and one are in different views.
The general theorem derives a common commitment starting with this spread. -/
theorem skewedCutCommit :
    sampled 0 29 = 1 ∧ sampled 1 29 = 0 ∧
    ∃ x, ∀ p, online p → ∃ w, By trace
      (29 + 2 * Bootstrap.stepBy budget 1 1 + committee.f * budget.nextBy +
       budget.decisionBy + budget.status + budget.localWork) (.committed p w x) := by
  have cut := cutAt 29 1 (by decide) (fun p _ => by simp [sampled]; split <;> decide)
  refine ⟨rfl, rfl, ?_⟩
  exact boundedFinalityFromCut honestRules rotation run observations cut
    (initial := 0) (fun _ _ => Nat.zero_le _) (fun _ _ _ => True.intro)

/-! A one-block global merge opportunity for lane slot 1 of 2. The previous
height gives the other lane priority. At height 3 a sample of two ballots
reduces the optional prefix to eight slots. After the silent first leader,
view one can read two frames under the four-frame policy. Only the first fits. -/

private def serviceHeight : LaneLiveness.Height :=
  ⟨committee, quorum, rotation, online, work, clock, budget, trace, history, 0, 0⟩

private def window : LaneLiveness.Window where
  base := 3
  lanes := 2
  slot := ⟨1, by decide⟩
  native _ := serviceHeight
  core _ := serviceHeight
  frontier k := k
  selection _ _ := .rotated 0 (LaneLiveness.directReservation 2 0) [8, 3]
  maxMerge _ := 4
  capacity _ := 11

private theorem served : LaneLiveness.Served window 1 1 where
  consensus _ _ :=
    ⟨honestRules, run, observations, ⟨rfl, (by decide : 0 ≤ 1)⟩, fun _ _ _ => True.intro⟩
  applied k hk := by
    have : k = 0 := by omega
    subst k
    intro _ _ _ _ _ _
    rfl
  fairOrigin _ _ _ _ _ _ := ⟨0, LaneLiveness.directReservation 2 0, [8, 3], rfl⟩
  positiveLimit _ _ := (by decide : 0 < 4)

private theorem reads : LaneLiveness.ReadableThrough window 1 1 := by
  intro k _ _ _ x used demand costs _ selected
  cases selected
  exact ⟨8, [3], rfl, (by decide : 8 ≤ 11)⟩

/-- The verified two-ballot fixture holds back the second frame while the original
full-width frame and zero-cost frames still advance. A new empty offer releases the prefix. -/
theorem ballotReservation :
    LaneLiveness.packed 1 0 2 0 [1, 1] = 1 ∧
    LaneLiveness.freshCapacity 11 (LaneLiveness.directReservation 2 0) = 8 ∧
    LaneLiveness.directReservation 0 3 = 3 ∧
    LaneLiveness.directReservation 2 3 = 3 ∧
    LaneLiveness.directReservation 2 4 = 4 ∧
    LaneLiveness.packed 11 3 2 0 [8, 3] = 1 ∧
    LaneLiveness.packed 11 0 2 0 [8, 3] = 2 ∧
    LaneLiveness.packed 11 3 4 0 [0, 11, 0, 1] = 3 ∧
    LaneLiveness.packed 11 3 3 0 [9, 0, 1] = 2 ∧
    LaneLiveness.packed 11 3 3 0 [5, 3, 1] = 2 ∧
    LaneLiveness.packed 11 3 1 0 [0, 1] = 1 ∧
    LaneLiveness.packed 11 12 2 0 [1, 1] = 1 ∧
    LaneLiveness.Selection.count 2 11 false (.rotated 8 3 [0, 3]) = 1 := by decide +kernel

/-- The bounds and origin assumptions are jointly satisfiable at a real first
turn of the abstract merge scheduler. The honest quorum commits after a failed
view, and the selected lane advances one native height. -/
theorem congestedFirstTurn :
    LaneLiveness.Served window 1 1 ∧ LaneLiveness.ReadableThrough window 1 1 ∧
    window.frontier 0 < window.frontier 1 :=
  ⟨served, reads, LaneLiveness.firstTurnAdvances served reads (by decide) rfl (by decide)⟩

/-- One admitted block with no successor workload. Readiness holds only at the
initial prefix and time. The large handoff allowance must never be charged. -/
private def terminal : ChainGrowth.Service (fun _ => serviceHeight) 1 where
  ready past start := past = [] ∧ start = 7
  handoff _ := 1000
  live _ _ := served.consensus 0 (by decide)
  next := by intro past _ _ _ impossible _; omega

theorem lastHeightNeedsNoHandoff :
    (∀ x prior t, ¬ terminal.ready (x :: prior) t) ∧
    ∃ suffix finish, suffix.length = 1 ∧
      ChainGrowth.Settled (fun _ => serviceHeight) terminal.handoff [] 7 suffix finish ∧
      finish ≤ 7 + serviceHeight.deadline := by
  refine ⟨by simp [terminal], ?_⟩
  have cap : ∀ p : List Value, 0 ≤ p.length → p.length + 1 < 1 → terminal.handoff p ≤ 0 := by
    intro p _ impossible
    omega
  simpa using ChainGrowth.reachesBy terminal 1 (past := []) (start := 7)
    (blockCap := serviceHeight.deadline) (handoffCap := 0) ⟨rfl, rfl⟩ (by decide)
    (fun _ _ _ => Nat.le_refl _) cap

end Sumeragi.Liveness.Witness
