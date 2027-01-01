import Sumeragi.CompiledBuildStateProgram
import Sumeragi.CompiledOwnProposal
import Sumeragi.CompiledViewInvariantProgram

/-! # The leader's build state machine and the block store

Theorems over `CompiledBuildStateProgram`, the projection of the reviewed MIR of every
writer of `Core.view`, `Core.build`, `Core.fresh_build` and `Core.high_tc` onto
`St = (view, build, fresh_build.is_some(), high_tc)`, and of every writer of
`Core.blocks` onto `Store`.

**The build invariant.** Above view zero a busy build has either a TC of
`view − 1` with no high or with an exclusion at build time, or a newer TC
stored while awaiting an advance. A retry is a separate monitored transition.
It needs a pending re-proposal, an idle builder, the fetch deadline, the
requested high block and a matching alternate (`retry_allowed`). The current
alternate is checked again at dispatch by `authoredAttachments`. No invariant
assumes that a particular alternate is retained through asynchronous authoring.

* `Step` has one constructor per compiled writer (`CompiledBuildStateProgram.models`);
  the inlined callees (`request_build`, `wait_for_work`, `request_authoring`,
  `reset_view`, `restore_round`) are part of their callers' models, and their call
  sites are checked (`CompiledBuildStateProgram.inlined`).
* `step_inv`: every step preserves `Inv`. `inv_blank`, `inv_enter`: it holds at
  `Core::blank` and after every height entry. `restore_inv`: after `restore_round`,
  given the named hypothesis that the build is idle; `enter_idle` discharges it for the
  compiled call (`enter_height` runs `reset_view` at bb22, which dominates the call at
  bb72 with no modeled call between; translator check).
* `busy_created`: only `propose` and `retry_excluded_high` can start a busy build
  from idle. All other calls to `request_build` run in an already busy state.
* `gate_of_reach`: at a reachable call of `request_authoring`, a preceding TC
  with a high requires an exclusion. This is a comparison on observed inputs.
  Certificate verification is a separate premise of the proposal rule.

**Views.** `Core.view` is written only by `advance_to`, `enter_height` and
`restore_round` (`CompiledViewInvariantProgram.viewWriters`, the view-invariant writer
inventory, reused). `advance_to` and `enter_height` call `reset_view` in the block that
writes the view (`advanceTo`, `enterHeight`; `advanceTo_view` is
`CompiledViewInvariantProgram.advanceView`). So no build state survives a view change.

**The block store.** `storeReach_keyed`: every `Core.blocks` reached from `Core::blank`'s
empty map through the compiled insertions (`propose_block` and `on_body`, both keyed by
`AvailableBody::hash` of the inserted body), `prune_bodies`' retain and
`flush_pending_apply`'s removal is `Keyed` for the hash function, an uninterpreted
parameter. -/
namespace Sumeragi.CompiledBuildState

open CompiledBuildStateProgram CompiledOwnProposalProgram CompiledOwnProposal
open CompiledJustifyProgram (TcHead Exclusion permitsFresh)

/-! ## The invariant -/

/-- A build is in progress: `build ≠ Build::Idle` or `fresh_build.is_some()`. -/
def Busy (s : St) : Prop := s.build ≠ .idle ∨ s.fresh = true

/-- A preceding TC permits building when it lacks a high or an observed alternate
satisfies the exclusion rule. This predicate does not authenticate either certificate. -/
def BuildGate (tc : TcHead) : Prop :=
  tc.high = none ∨ ∃ w, permitsFresh tc w = true

/-- Above view zero a busy build keeps its preceding TC or a strictly newer TC. -/
def Inv (s : St) : Prop :=
  0 < s.view.toNat → Busy s →
    ∃ tc, s.highTc = some tc ∧
      ((tc.view.toNat + 1 = s.view.toNat ∧ BuildGate tc) ∨ s.view.toNat ≤ tc.view.toNat)

theorem Inv.gate {s : St} (inv : Inv s) (busy : Busy s) :
    ∀ tc, s.highTc = some tc → tc.view.toNat + 1 = s.view.toNat → BuildGate tc := by
  intro tc high view
  obtain ⟨tc', high', h⟩ := inv (by omega) busy
  rw [high] at high'
  obtain rfl := Option.some.inj high'
  rcases h with ⟨_, gate⟩ | le
  · exact gate
  · omega

/-- Exact observations needed to request fresh work from a stalled fetch. A timer
cannot justify a retry on its own. In particular the witness is the observed slot. -/
theorem retry_allowed (i : RetryIn) (s : St) :
    retryAllowed i s = true ↔
      ((i.repropose = true ∧ s.build = .idle) ∧
        i.now.toNat ≥ min (i.entered.toNat + i.fetchRetry.toNat) u64Max.toNat) ∧
      ∃ tc, s.highTc = some tc ∧
        (tc.view.toNat + 1 = s.view.toNat ∧
          ∃ q, tc.high = some q ∧ q.fields.value.blockHash = i.hash) ∧
        ∃ w, i.alternate = some w ∧ permitsFresh tc w = true := by
  simp only [retryAllowed, Bool.and_eq_true, decide_eq_true_eq, Option.any_eq_true, beq_iff_eq]

theorem not_busy {s : St} (build : s.build = .idle) (fresh : s.fresh = false) : ¬ Busy s := by
  rintro (h | h)
  · exact h build
  · rw [fresh] at h
    cases h

theorem busy_of_ne {s : St} (h : s.build ≠ .idle) : Busy s := Or.inl h

theorem inv_idle {s : St} (idle : ¬ Busy s) : Inv s := fun _ b => absurd b idle

theorem inv_zero {s : St} (zero : s.view = 0) : Inv s := fun pos _ => by
  rw [zero] at pos
  exact absurd pos (by decide)

/-- The view and `Core.high_tc` are unchanged. -/
def Frame (s s' : St) : Prop := s'.view = s.view ∧ s'.highTc = s.highTc

theorem Frame.refl (s : St) : Frame s s := ⟨rfl, rfl⟩

theorem Frame.trans {a b c : St} (h₁ : Frame a b) (h₂ : Frame b c) : Frame a c :=
  ⟨h₂.1.trans h₁.1, h₂.2.trans h₁.2⟩

theorem inv_frame {s s' : St} (inv : Inv s) (frame : Frame s s') (busy : Busy s' → Busy s) : Inv s' := by
  intro pos b
  rw [frame.1] at pos
  rw [frame.1, frame.2]
  exact inv pos (busy b)

/-! ## Each compiled writer -/

theorem frame_aimProposal (i : AimIn) (s : St) : Frame s (aimProposal i s) := by
  unfold aimProposal
  repeat' split
  all_goals exact ⟨rfl, rfl⟩

/-- Only the successor of the committed tip can take the pacemaker's new due time.
An overflowing tip has no successor. -/
theorem aim_scheduled (i : AimIn) {s : St} {due : UInt64} (scheduled : s.build = .scheduled due) :
    aimProposal i s =
      if i.halted || checkedAdd i.tipHeight 1 != some i.height || i.awaiting then s
      else { s with build := .scheduled i.due } := by
  simp only [aimProposal, scheduled]

theorem frame_requestBuild (r : RequestIn) (s : St) : Frame s (requestBuild r s) := by
  unfold requestBuild
  split <;> exact ⟨rfl, rfl⟩

theorem frame_waitForWork (req : UInt64) (ready tooLarge : Bool) (r : RequestIn) (wake : UInt64)
    (s : St) : Frame s (waitForWork req ready tooLarge r wake s) := by
  unfold waitForWork
  split
  · split
    · exact ⟨rfl, rfl⟩
    · exact (show Frame s { s with fresh := false } from ⟨rfl, rfl⟩).trans (frame_requestBuild r _)
  · exact ⟨rfl, rfl⟩

theorem frame_buildTick (i : TickIn) (s : St) : Frame s (buildTick i s) := by
  unfold buildTick
  repeat' split
  all_goals first
    | exact Frame.refl _
    | exact frame_requestBuild _ _
    | exact frame_waitForWork _ _ _ _ _ _

theorem frame_onPayloadBuilt (i : BuiltIn) (s : St) : Frame s (onPayloadBuilt i s) := by
  unfold onPayloadBuilt
  repeat' split
  all_goals first
    | exact Frame.refl _
    | exact ⟨rfl, rfl⟩
    | exact frame_waitForWork _ _ _ _ _ _

theorem frame_onPayloadReady (i : ReadyIn) (s : St) : Frame s (onPayloadReady i s) := by
  unfold onPayloadReady
  repeat' split
  all_goals first
    | exact Frame.refl _
    | exact ⟨rfl, rfl⟩
    | exact frame_requestBuild _ _

theorem frame_authoringEffect (a : AuthoringIn) (s : St) : Frame s (authoringEffect a s) := by
  unfold authoringEffect
  split <;> exact ⟨rfl, rfl⟩

theorem frame_onControlWitnessBuilt (i : WitnessIn) (a : AuthoringIn) (s : St) :
    Frame s (onControlWitnessBuilt i a s) := by
  unfold onControlWitnessBuilt
  split
  · exact frame_authoringEffect a s
  · exact Frame.refl s

theorem frame_blockEffect (b : Option Me) (s : St) : Frame s (blockEffect b s) := by
  unfold blockEffect
  split <;> exact ⟨rfl, rfl⟩

theorem frame_reproposeEffect (i : ReproposeIn) (b : Option Me) (s : St) :
    Frame s (reproposeEffect i b s) := by
  unfold reproposeEffect
  split
  · exact frame_blockEffect b s
  · exact Frame.refl s

theorem frame_authoredEffect (i : AuthoredIn) (b : Option Me) (s : St) :
    Frame s (authoredEffect i b s) := by
  unfold authoredEffect
  repeat' split
  all_goals first | exact frame_blockEffect b s | exact ⟨rfl, rfl⟩

theorem frame_proposeEffect (i : ProposeIn) (due : UInt64) (r : RequestIn) (b : Option Me) (s : St) :
    Frame s (proposeEffect i due r b s) := by
  unfold proposeEffect
  split
  · exact ⟨rfl, rfl⟩
  · exact frame_requestBuild r s
  · exact frame_blockEffect b s
  · exact Frame.refl s
  · exact Frame.refl s

/-- A timing hint can move an existing scheduled build but cannot start a build. -/
theorem grows_aimProposal (i : AimIn) (s : St) (b : Busy (aimProposal i s)) : Busy s := by
  cases h : s.build with
  | scheduled _ => exact busy_of_ne (by rw [h]; simp)
  | _ => simp only [aimProposal, h] at b; exact b

/-- `build_tick` changes the build only from `Scheduled`, `Requested` or `IdleWait`. -/
theorem grows_buildTick (i : TickIn) (s : St) (b : Busy (buildTick i s)) : Busy s := by
  cases h : s.build with
  | idle =>
    simp only [buildTick, h] at b
    exact b
  | scheduled _ => exact busy_of_ne (by rw [h]; simp)
  | requested _ _ _ => exact busy_of_ne (by rw [h]; simp)
  | idleWait _ _ => exact busy_of_ne (by rw [h]; simp)

/-- `on_payload_built` changes the build only from `Requested`. -/
theorem grows_onPayloadBuilt (i : BuiltIn) (s : St) (b : Busy (onPayloadBuilt i s)) : Busy s := by
  cases h : s.build with
  | requested _ _ _ => exact busy_of_ne (by rw [h]; simp)
  | idle =>
    simp only [onPayloadBuilt, h] at b
    split at b <;> exact b
  | scheduled _ => exact busy_of_ne (by rw [h]; simp)
  | idleWait _ _ => exact busy_of_ne (by rw [h]; simp)

/-- `on_payload_ready` changes the build only from `Requested` or `IdleWait`. -/
theorem grows_onPayloadReady (i : ReadyIn) (s : St) (b : Busy (onPayloadReady i s)) : Busy s := by
  cases h : s.build with
  | idle =>
    simp only [onPayloadReady, h] at b
    split at b <;> exact b
  | scheduled _ => exact busy_of_ne (by rw [h]; simp)
  | requested _ _ _ => exact busy_of_ne (by rw [h]; simp)
  | idleWait _ _ => exact busy_of_ne (by rw [h]; simp)

/-- `on_control_witness_built` reaches `request_authoring` only for a requested build. -/
theorem witnessCalls_requested {i : WitnessIn} {s : St} (h : witnessCalls i s = true) :
    ∃ r d ready, s.build = .requested r d ready ∧ s.fresh = true := by
  unfold witnessCalls at h
  split at h
  · cases h
  · split at h
    · rename_i r d ready hb
      simp only [Bool.and_eq_true] at h
      exact ⟨r, d, ready, hb, h.1.1.1⟩
    · cases h

theorem busy_of_witnessCalls {i : WitnessIn} {s : St} (h : witnessCalls i s = true) : Busy s := by
  obtain ⟨_, _, _, hb, _⟩ := witnessCalls_requested h
  exact busy_of_ne (by rw [hb]; simp)

theorem grows_onControlWitnessBuilt (i : WitnessIn) (a : AuthoringIn) (s : St)
    (b : Busy (onControlWitnessBuilt i a s)) : Busy s := by
  unfold onControlWitnessBuilt at b
  split at b
  · rename_i calls
    exact busy_of_witnessCalls calls
  · exact b

theorem grows_blockEffect (e : Option Me) (s : St) (b : Busy (blockEffect e s)) : Busy s := by
  unfold blockEffect at b
  split at b
  · exact b
  · exact absurd b (not_busy rfl rfl)

theorem grows_reproposeEffect (i : ReproposeIn) (e : Option Me) (s : St)
    (b : Busy (reproposeEffect i e s)) : Busy s := by
  unfold reproposeEffect at b
  split at b
  · exact grows_blockEffect e s b
  · exact b

theorem grows_authoredEffect (i : AuthoredIn) (e : Option Me) (s : St)
    (b : Busy (authoredEffect i e s)) : Busy s := by
  cases h : s.build with
  | idle => simpa only [authoredEffect, h] using b
  | scheduled _ => exact busy_of_ne (by rw [h]; simp)
  | requested _ _ _ => exact busy_of_ne (by rw [h]; simp)
  | idleWait _ _ => exact busy_of_ne (by rw [h]; simp)

/-- `propose` schedules only at view zero. -/
theorem propose_schedule {i : ProposeIn} (h : propose i = .schedule) : i.view = 0 := by
  unfold propose at h
  cases he : i.eligible with
  | none => simp [he] at h
  | some me =>
    simp only [he] at h
    by_cases hz : (i.view == 0) = true
    · simpa using hz
    · simp only [hz, Bool.false_eq_true, ite_false] at h
      repeat' split at h
      all_goals simp at h

theorem enter_idle (s : St) : ¬ Busy (enterHeight s) := not_busy rfl rfl

theorem idle_restoreRound (r : RestoreIn) {s : St} (idle : ¬ Busy s) : ¬ Busy (restoreRound r s) := by
  unfold restoreRound
  split
  · exact idle
  · split
    · exact idle
    · dsimp only
      split
      · exact idle
      · exact idle

theorem inv_advanceTo (w : UInt64) (awaiting : Bool) {s : St} (inv : Inv s) : Inv (advanceTo w awaiting s) := by
  unfold advanceTo
  split
  · exact inv
  · split
    · exact inv
    · exact inv_idle (not_busy rfl rfl)

theorem inv_storeTc (tc : TcHead) {s : St} (inv : Inv s) : Inv (storeTc tc s) := by
  unfold storeTc
  split
  · split
    · rename_i newer
      intro pos busy
      obtain ⟨old, hold, h⟩ := inv pos busy
      refine ⟨tc, rfl, Or.inr ?_⟩
      rw [hold] at newer
      simp only [CompiledLearnProgram.newerTc, Option.map_some, Option.all_some, decide_eq_true_eq] at newer
      have lt : old.view.toNat < tc.view.toNat := UInt64.lt_iff_toNat_lt.mp newer
      show s.view.toNat ≤ tc.view.toNat
      rcases h with ⟨hv, _⟩ | hv <;> omega
    · exact inv
  · exact inv

/-! ## Steps and reachability -/

/-- One compiled write of the projected state, by writer (`CompiledBuildStateProgram.models`).
Each constructor's hypotheses are the observations its model reads. -/
inductive Step : St → St → Prop where
  /-- `propose()` (from `advance_to`, `enter_height`, `restore_round`): it reads `Core.view`
  and `Core.high_tc` itself. -/
  | propose (s : St) (i : ProposeIn) (view : i.view = s.view) (high : i.highTc = s.highTc)
      (due : UInt64) (r : RequestIn) (b : Option Me) : Step s (proposeEffect i due r b s)
  /-- The driver supplies a timing hint after parent application. -/
  | aim (s : St) (i : AimIn) : Step s (aimProposal i s)
  /-- A pending high fetch may trigger a fresh request on its retry deadline. -/
  | retry (s : St) (i : RetryIn) : Step s (retryExcludedHigh i s)
  /-- `try_repropose()` → `propose_block`. -/
  | repropose (s : St) (i : ReproposeIn) (b : Option Me) : Step s (reproposeEffect i b s)
  /-- `on_payload_authored` → `propose_block`. -/
  | authored (s : St) (i : AuthoredIn) (b : Option Me) : Step s (authoredEffect i b s)
  /-- `build_tick()` (from `timers::on_tick`). -/
  | tick (s : St) (i : TickIn) : Step s (buildTick i s)
  /-- `on_payload_built`. -/
  | built (s : St) (i : BuiltIn) : Step s (onPayloadBuilt i s)
  /-- `on_payload_ready`. -/
  | ready (s : St) (i : ReadyIn) : Step s (onPayloadReady i s)
  /-- `on_control_witness_built` → `request_authoring`. -/
  | witness (s : St) (i : WitnessIn) (a : AuthoringIn) : Step s (onControlWitnessBuilt i a s)
  /-- `commit_height`'s build reset. -/
  | commit (s : St) : Step s (commitClear s)
  /-- `advance_to(w, _)`; `awaiting` is `Core.awaiting`. -/
  | advance (s : St) (w : UInt64) (awaiting : Bool) : Step s (advanceTo w awaiting s)
  /-- `enter_height` up to its final `propose`. -/
  | enter (s : St) : Step s (enterHeight s)
  /-- `enter_height` → `restore_round` up to its view write. -/
  | enterRestore (s : St) (r : RestoreIn) : Step s (restoreRound r (enterHeight s))
  /-- `on_verified_tc`'s store. -/
  | verifiedTc (s : St) (tc : TcHead) : Step s (storeTc tc s)

/-- **Every step preserves the invariant.** -/
theorem step_inv {s s' : St} (inv : Inv s) (step : Step s s') : Inv s' := by
  cases step with
  | propose i view high due r b =>
    unfold proposeEffect
    cases hp : propose i with
    | schedule => exact inv_zero (show s.view = 0 from view ▸ propose_schedule hp)
    | build =>
      obtain ⟨tc, hh, hv, hn⟩ := propose_build hp
      have frame := frame_requestBuild r s
      intro _ _
      refine ⟨tc, frame.2.trans (high ▸ hh), Or.inl ⟨?_, Or.inl hn⟩⟩
      rw [frame.1, ← view]
      exact hv
    | block body j => exact inv_frame inv (frame_blockEffect b s) (grows_blockEffect b s)
    | fetch q => exact inv
    | idle => exact inv
  | aim i => exact inv_frame inv (frame_aimProposal i s) (grows_aimProposal i s)
  | retry i =>
    unfold retryExcludedHigh
    split
    · rename_i allowed
      obtain ⟨_, tc, hh, ⟨hv, _⟩, w, _, permit⟩ := (retry_allowed i s).mp allowed
      have frame := frame_requestBuild i.request s
      intro _ _
      exact ⟨tc, frame.2.trans hh, Or.inl ⟨hv.trans (congrArg UInt64.toNat frame.1.symm), Or.inr ⟨w, permit⟩⟩⟩
    · exact inv
  | repropose i b => exact inv_frame inv (frame_reproposeEffect i b s) (grows_reproposeEffect i b s)
  | authored i b => exact inv_frame inv (frame_authoredEffect i b s) (grows_authoredEffect i b s)
  | tick i => exact inv_frame inv (frame_buildTick i s) (grows_buildTick i s)
  | built i => exact inv_frame inv (frame_onPayloadBuilt i s) (grows_onPayloadBuilt i s)
  | ready i => exact inv_frame inv (frame_onPayloadReady i s) (grows_onPayloadReady i s)
  | witness i a =>
    exact inv_frame inv (frame_onControlWitnessBuilt i a s) (grows_onControlWitnessBuilt i a s)
  | commit => exact inv_idle (not_busy rfl rfl)
  | advance w awaiting => exact inv_advanceTo w awaiting inv
  | enter => exact inv_idle (enter_idle s)
  | enterRestore r => exact inv_idle (idle_restoreRound r (enter_idle s))
  | verifiedTc tc => exact inv_storeTc tc inv

/-- States reachable from `Core::blank` or a height entry through compiled steps. -/
inductive Reach : St → Prop where
  | blank : Reach blankSt
  | entry (s₀ : St) : Reach (enterHeight s₀)
  | step {s s' : St} (before : Reach s) (step : Step s s') : Reach s'

theorem inv_blank : Inv blankSt := inv_idle (not_busy rfl rfl)

/-- **Fresh height entry.** -/
theorem inv_enter (s₀ : St) : Inv (enterHeight s₀) := inv_idle (enter_idle s₀)

/-- **Restored entry.** `restore_round` sets `Core.high_tc` and may raise the view without
calling `reset_view`; the invariant holds afterwards when the build is idle before it
(`idle`). For the compiled call `enter_idle` discharges `idle` (`Step.enterRestore`). -/
theorem restore_inv (r : RestoreIn) {s : St} (idle : ¬ Busy s) : Inv (restoreRound r s) :=
  inv_idle (idle_restoreRound r idle)

/-- **The invariant holds in every reachable state.** -/
theorem reach_inv {s : St} (reach : Reach s) : Inv s := by
  induction reach with
  | blank => exact inv_blank
  | entry s₀ => exact inv_enter s₀
  | step _ step ih => exact step_inv ih step

/-! ## The bounded wait for work (`specs/sumeragi.md` §6.10) -/

/-- The build waits for work until some wake time. -/
def Waiting (s : St) : Prop := ∃ req wake, s.build = .idleWait req wake

theorem not_waiting_requestBuild (r : RequestIn) (s : St) : ¬ Waiting (requestBuild r s) := by
  unfold requestBuild Waiting
  split <;> simp

/-- The admission owner defers an exact authored block: the build waits until the retry time. -/
theorem deferred_waits {i : AuthoredIn} {b : Option Me} {s : St} {req deadline : UInt64} {ready : Bool}
    (requested : s.build = .requested req deadline ready) (fresh : s.fresh = true)
    (current : (authoredCandidate { i with requested := some req.toNat }).isSome = true)
    (defer : i.deferReservation = true) :
    (authoredEffect i b s).build = .idleWait req i.retryWake := by
  obtain ⟨candidate, found⟩ := Option.isSome_iff_exists.mp current
  simp only [authoredEffect, requested, fresh, Bool.not_true, Bool.false_eq_true, if_false, found]
  rw [if_pos defer]

/-- **No writer moves the wake time of a wait.** A step keeps the wait as it is or ends it. -/
theorem step_waiting {s s' : St} {req wake : UInt64} (step : Step s s')
    (waiting : s.build = .idleWait req wake) :
    s'.build = .idleWait req wake ∨ ¬ Waiting s' := by
  have block (b : Option Me) : (blockEffect b s).build = .idleWait req wake ∨ ¬ Waiting (blockEffect b s) := by
    cases b <;> simp [blockEffect, waiting, Waiting]
  cases step with
  | propose i view high due r b =>
    unfold proposeEffect
    split
    · exact .inr (by simp [Waiting])
    · exact .inr (not_waiting_requestBuild r s)
    · exact block b
    · exact .inl waiting
    · exact .inl waiting
  | aim i => exact .inl (by simp [aimProposal, waiting])
  | retry i =>
    exact .inl (by simp [retryExcludedHigh, retryAllowed, waiting])
  | repropose i b =>
    unfold reproposeEffect
    split
    · exact block b
    · exact .inl waiting
  | authored i b => exact .inl (by simp [authoredEffect, waiting])
  | tick i =>
    simp only [buildTick, waiting]
    split
    · exact .inr (not_waiting_requestBuild _ s)
    · exact .inl waiting
  | built i => exact .inl (by simp [onPayloadBuilt, waiting])
  | ready i =>
    simp only [onPayloadReady, waiting]
    split
    · exact .inl waiting
    · split
      · exact .inr (not_waiting_requestBuild _ s)
      · exact .inl waiting
  | witness i a => exact .inl (by simp [onControlWitnessBuilt, witnessCalls, waiting])
  | commit => exact .inr (by simp [commitClear, Waiting])
  | advance w awaiting =>
    unfold advanceTo
    split
    · exact .inl waiting
    · split
      · exact .inl waiting
      · exact .inr (by simp [resetView, Waiting])
  | enter => exact .inr (by simp [enterHeight, resetView, Waiting])
  | enterRestore r =>
    refine .inr fun ⟨_, _, held⟩ => idle_restoreRound r (enter_idle s) (busy_of_ne ?_)
    rw [held]; simp
  | verifiedTc tc =>
    refine .inl ?_
    unfold storeTc
    split
    · split <;> exact waiting
    · exact waiting

/-- While a wait lasts, any number of steps leaves its request and wake time as they were. -/
theorem waiting_fixed {path : Nat → St} {n : Nat} {req wake : UInt64}
    (steps : ∀ k < n, Step (path k) (path (k + 1))) (start : (path 0).build = .idleWait req wake)
    (lasts : ∀ k ≤ n, Waiting (path k)) : (path n).build = .idleWait req wake := by
  induction n with
  | zero => exact start
  | succ n ih =>
    have before := ih (fun k h => steps k (by omega)) (fun k h => lasts k (by omega))
    exact (step_waiting (steps n (by omega)) before).resolve_right (not_not_intro (lasts _ (Nat.le_refl _)))

/-- A tick at or after the wake time ends the wait. An eligible leader requests a new build in it. -/
theorem wait_ends {i : TickIn} {s : St} {req wake : UInt64} (waiting : s.build = .idleWait req wake)
    (due : wake ≤ i.now) :
    ¬ Waiting (buildTick i s) ∧ ∀ me, i.request.eligible = some me →
      (buildTick i s).build = .requested i.request.req i.request.deadline false ∧
        (buildTick i s).fresh = true := by
  have tick : buildTick i s = requestBuild i.request s := by simp [buildTick, waiting, due]
  rw [tick]
  exact ⟨not_waiting_requestBuild _ s, fun me eligible => by simp [requestBuild, eligible]⟩

/-- **The wait after a deferred authoring is bounded.** If authoring at local time `now` arms a wake
time of at most `now + interval`, as `now.saturating_add(interval)` does, then the wait it starts is
over after the first tick at or after `now + interval`, whatever steps ran in between.
`on_payload_authored` takes the smaller of the payload retry interval and the build timeout as
`interval`. Work that arrives earlier can only end it sooner. That the node delivers such a tick
(`DriverTick`) and what the new request returns are outside this theorem. -/
theorem deferred_wait_bounded {i : AuthoredIn} {b : Option Me} {path : Nat → St} {n : Nat} {s : St}
    {req deadline : UInt64} {ready : Bool} {now interval : Nat} {tick : TickIn}
    (requested : s.build = .requested req deadline ready) (fresh : s.fresh = true)
    (current : (authoredCandidate { i with requested := some req.toNat }).isSome = true)
    (defer : i.deferReservation = true) (armed : i.retryWake.toNat ≤ now + interval)
    (start : path 0 = authoredEffect i b s) (steps : ∀ k < n, Step (path k) (path (k + 1)))
    (lasts : ∀ k ≤ n, Waiting (path k)) (due : now + interval ≤ tick.now.toNat) :
    ¬ Waiting (buildTick tick (path n)) := by
  have first : (path 0).build = .idleWait req i.retryWake :=
    start ▸ deferred_waits requested fresh current defer
  exact (wait_ends (waiting_fixed steps first lasts)
    (UInt64.le_iff_toNat_le.mpr (Nat.le_trans armed due))).1

/-- Only the entry decision or a qualified fetch retry can start a build. -/
theorem busy_created {s s' : St} (step : Step s s') (idle : ¬ Busy s) (busy : Busy s') :
    (∃ i due r b, s' = proposeEffect i due r b s ∧ i.view = s.view ∧ i.highTc = s.highTc ∧
      (propose i = .schedule ∧ s.view = 0 ∨
        propose i = .build ∧ ∃ tc, s.highTc = some tc ∧ tc.view.toNat + 1 = s.view.toNat ∧ tc.high = none)) ∨
    (∃ i, retryAllowed i s = true ∧ s' = requestBuild i.request s) := by
  cases step with
  | retry i =>
    unfold retryExcludedHigh at *
    split at busy
    · rename_i allowed
      exact Or.inr ⟨i, allowed, if_pos allowed⟩
    · exact absurd busy idle
  | propose i view high due r b =>
    left
    refine ⟨i, due, r, b, rfl, view, high, ?_⟩
    cases hp : propose i with
    | schedule => exact Or.inl ⟨rfl, view ▸ propose_schedule hp⟩
    | build =>
      obtain ⟨tc, hh, hv, hn⟩ := propose_build hp
      exact Or.inr ⟨rfl, tc, high ▸ hh, view ▸ hv, hn⟩
    | block body j =>
      simp only [proposeEffect, hp] at busy
      exact absurd (grows_blockEffect b s busy) idle
    | fetch q =>
      simp only [proposeEffect, hp] at busy
      exact absurd busy idle
    | idle =>
      simp only [proposeEffect, hp] at busy
      exact absurd busy idle
  | aim i => exact absurd (grows_aimProposal i s busy) idle
  | repropose i b => exact absurd (grows_reproposeEffect i b s busy) idle
  | authored i b => exact absurd (grows_authoredEffect i b s busy) idle
  | tick i => exact absurd (grows_buildTick i s busy) idle
  | built i => exact absurd (grows_onPayloadBuilt i s busy) idle
  | ready i => exact absurd (grows_onPayloadReady i s busy) idle
  | witness i a => exact absurd (grows_onControlWitnessBuilt i a s busy) idle
  | commit => exact absurd busy (not_busy rfl rfl)
  | advance w awaiting =>
    exfalso
    unfold advanceTo at busy
    split at busy
    · exact idle busy
    · split at busy
      · exact idle busy
      · exact not_busy rfl rfl busy
  | enter => exact absurd busy (enter_idle s)
  | enterRestore r => exact absurd busy (idle_restoreRound r (enter_idle s))
  | verifiedTc tc =>
    exfalso
    unfold storeTc at busy
    split at busy
    · split at busy <;> exact idle busy
    · exact idle busy

/-- At the call to `request_authoring`, a preceding TC must satisfy the build gate.
The alternate read before reservation need not be the same as the retry observation. -/
theorem gate_of_reach {s : St} (reach : Reach s) {w : WitnessIn} (calls : witnessCalls w s = true)
    {a : AuthoringIn} (view : a.view = s.view) (high : a.highTc = s.highTc) :
    ∀ tc, a.highTc = some tc → tc.view.toNat + 1 = a.view.toNat → BuildGate tc := by
  intro tc htc hv
  rw [high] at htc
  rw [view] at hv
  exact (reach_inv reach).gate (busy_of_witnessCalls calls) tc htc hv

/-- `advance_to`'s view is `CompiledViewInvariantProgram.advanceView` (the view-invariant
projection of the same block). -/
theorem advanceTo_view (w : UInt64) (awaiting : Bool) (s : St) :
    (advanceTo w awaiting s).view.toFin =
      CompiledViewInvariantProgram.advanceView s.view.toFin w.toFin awaiting := by
  unfold advanceTo CompiledViewInvariantProgram.advanceView
  by_cases h : w ≤ s.view
  · have h' : w.toFin ≤ s.view.toFin := UInt64.le_iff_toFin_le.mp h
    simp [h, h']
  · have h' : ¬ w.toFin ≤ s.view.toFin := fun c => h (UInt64.le_iff_toFin_le.mpr c)
    cases awaiting <;> simp [h, h', resetView]

/-! ## The block store -/

/-- One compiled edit of `Core.blocks`. -/
inductive StoreStep (hash : Nat → Nat) : Store → Store → Prop where
  /-- `propose_block`: `put_body(AvailableBody::hash(&block, crypto), block.clone())`. -/
  | block (st : Store) (b : Nat) : StoreStep hash st (putBody (hash b) b st)
  /-- `on_body`: `put_body(bh, block)` for `Some(bh) = wanted_body_hash(&block)`. -/
  | body (st : Store) (i : WantedIn) (b : Nat) : StoreStep hash st (onBody i hash b st)
  /-- `prune_bodies`: `blocks.retain(|bh, _| keep.contains(bh))`. -/
  | prune (st : Store) (keep : Nat → Bool) : StoreStep hash st (retainBodies keep st)
  /-- `flush_pending_apply`: `blocks.remove(&bh)`. -/
  | flush (st : Store) (k : Nat) : StoreStep hash st (removeBody k st)

/-- Stores reachable from `Core::blank`'s empty map. -/
inductive StoreReach (hash : Nat → Nat) : Store → Prop where
  | blank : StoreReach hash emptyStore
  | step {st st' : Store} (before : StoreReach hash st) (step : StoreStep hash st st') : StoreReach hash st'

theorem keyed_putBody {hash : Nat → Nat} {st : Store} (keyed : Keyed st hash) (b : Nat) :
    Keyed (putBody (hash b) b st) hash := by
  intro k x h
  cases h0 : st (hash b) with
  | some _ =>
    simp only [putBody, h0] at h
    exact keyed k x h
  | none =>
    simp only [putBody, h0] at h
    by_cases hk : k = hash b
    · simp only [hk, ite_true, Option.some.injEq] at h
      subst h
      exact hk.symm
    · simp only [hk, ite_false] at h
      exact keyed k x h

theorem wantedBodyHash_some {i : WantedIn} {hash : Nat → Nat} {b bh : Nat}
    (h : wantedBodyHash i hash b = some bh) : bh = hash b := by
  unfold wantedBodyHash at h
  split at h
  · cases h
  · split at h
    · cases h
    · exact (Option.some.inj h).symm

theorem storeStep_keyed {hash : Nat → Nat} {st st' : Store} (keyed : Keyed st hash)
    (step : StoreStep hash st st') : Keyed st' hash := by
  cases step with
  | block b => exact keyed_putBody keyed b
  | body i b =>
    unfold onBody
    split
    · exact keyed
    · rename_i bh hw
      rw [wantedBodyHash_some hw]
      exact keyed_putBody keyed b
  | prune keep =>
    intro k x h
    unfold retainBodies at h
    split at h
    · exact keyed k x h
    · cases h
  | flush k' =>
    intro k x h
    unfold removeBody at h
    split at h
    · cases h
    · exact keyed k x h

/-- **`keyed` derived.** Every reachable `Core.blocks` stores each body under its hash. -/
theorem storeReach_keyed {hash : Nat → Nat} {st : Store} (reach : StoreReach hash st) : Keyed st hash := by
  induction reach with
  | blank => intro _ _ h; cases h
  | step _ step ih => exact storeStep_keyed ih step

/-! ## A fresh build at view 1

From a height entry, `try_form_tc` → `on_verified_tc` stores the TC of view 0 without
PrepareQC and advances to view 1; `propose` requests a fresh build, the payload is built and
`on_control_witness_built` calls `request_authoring`, whose `gate` is derived. -/
namespace Example

def me : Me := ⟨0, 1⟩

/-- The TC of view 0 without PrepareQC. -/
def tcNoLock : TcHead := ⟨5, 0, true, none⟩

def s0 : St := enterHeight blankSt
def s1 : St := storeTc tcNoLock s0
def s2 : St := advanceTo 1 false s1
def p : ProposeIn := ⟨some me, 1, some tcNoLock, fun _ => none⟩
def r : RequestIn := ⟨some me, 0, 100⟩
def s3 : St := proposeEffect p 0 r none s2
def bi : BuiltIn := ⟨false, 0, false, false, true, false, true, r, 0⟩
def s4 : St := onPayloadBuilt bi s3
def w : WitnessIn := ⟨false, 0, false, false⟩
def a : AuthoringIn := ⟨some me, 1, some tcNoLock⟩

theorem p_builds : propose p = .build := rfl

theorem s4_eq : s4 = ⟨1, .requested 0 u64Max false, true, some tcNoLock⟩ := rfl

theorem reach4 : Reach s4 :=
  .step (.step (.step (.step (.entry blankSt) (.verifiedTc s0 tcNoLock)) (.advance s1 1 false))
    (.propose s2 p rfl rfl 0 r none)) (.built s3 bi)

theorem calls4 : witnessCalls w s4 = true := rfl

/-- `gate` at the `request_authoring` of the run, derived from `reach4`. -/
theorem gate4 : ∀ tc, a.highTc = some tc → tc.view.toNat + 1 = a.view.toNat → BuildGate tc :=
  gate_of_reach reach4 calls4 rfl rfl

theorem stored4 : requestAuthoring a = some (some tcNoLock) := rfl

/-- The deferred authoring of the built block waits until 5000. A tick one millisecond earlier
keeps the wait; the tick at 5000 requests build 1. -/
theorem deferred4 :
    let i : AuthoredIn := ⟨false, some me, true, false, false, some 0, 0, some (some tcNoLock), false, 1, 1, 1, 1,
      false, false, false, true, true, 5000, 40, none⟩
    let waits := authoredEffect i (some me) s4
    let tick (now : UInt64) := buildTick ⟨now, ⟨some me, 1, now + 100⟩, now + 5000⟩ waits
    waits.build = .idleWait 0 5000 ∧ tick 4999 = waits ∧ (tick 5000).build = .requested 1 5100 false := by
  decide +kernel

/-- The preceding TC names a high. Only an observed contrary TC can enable the
first retry at the deadline. The same high or an absent witness leaves the build idle. -/
def locked : TcHead :=
  ⟨5, 0, true, some ⟨⟨.prepare, 1, 0, 5, 0, ⟨7, 8⟩⟩, [0, 1, 2], 0⟩⟩

def fetching : St := advanceTo 1 false (storeTc locked s0)
def retryInput : RetryIn := ⟨true, 110, 100, 10, 7, some ⟨tcNoLock, true, true, true⟩, r⟩

theorem retry_starts :
    retryExcludedHigh { retryInput with now := 109 } fetching = fetching ∧
    retryExcludedHigh { retryInput with alternate := none } fetching = fetching ∧
    retryExcludedHigh { retryInput with alternate := some ⟨locked, true, true, true⟩ } fetching = fetching ∧
    (retryExcludedHigh retryInput fetching).build = .requested 0 100 false := by
  decide +kernel

theorem retry_reachable : Reach (retryExcludedHigh retryInput fetching) :=
  .step (.step (.step (.entry blankSt) (.verifiedTc s0 locked))
    (.advance (storeTc locked s0) 1 false)) (.retry fetching retryInput)

/-- The store after `on_body` of block body `40` with the hash `b / 10`. -/
def hash : Nat → Nat := fun b => b / 10

theorem store4 : StoreReach hash (onBody ⟨true, false, true, false, false⟩ hash 40 emptyStore) :=
  .step .blank (.body _ _ _)

theorem keyed4 : Keyed (onBody ⟨true, false, true, false, false⟩ hash 40 emptyStore) hash :=
  storeReach_keyed store4

end Example

end Sumeragi.CompiledBuildState
