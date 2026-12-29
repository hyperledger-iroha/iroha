import Sumeragi.RestartSigning

/-! Satisfiable restart instances.

One key (member 0 of the four-validator committee `[0, 1, 2, 3]`) at height 3.

* Resume (R4): the key reserves and signs Prepare `x` at view 0, the store
  acknowledges that record, the node crashes and restarts. The compiled
  `restore` classifies the record as R4 and enters height 3; `restore_round`'s
  cached `record_vote` rebuilds the recorded vote; the re-sent Prepare is the
  pre-crash event at index 0; a conflicting Prepare `y` in view 0 is refused by
  the compiled `try_prepare` guard and is not allowed by the signer rule.
* Lost record (R2): the compiled `restore` marks the key unanchored and reports
  `RecordMissing`; once anchored at a height where it never signed, the empty
  durable prefix matches and a fresh Prepare is admissible. -/
namespace Sumeragi.RestartSigning.Witness
open CompiledSigningProgram CompiledSigning CompiledSigningTrace
open SigningRefinement (View)

def x : Value := ⟨7, 11⟩
def y : Value := ⟨9, 13⟩

/-- The acknowledged record: the Prepare reservation for `x` at view 0 and its signature. -/
def R : RecordImage := {prepare := some ⟨0, x⟩, signature := some 42}

/-- The pre-crash stream at height 3. -/
def base (t : Nat) : Event := if t = 0 then .prepare 0 x else .idle

theorem base_follows : Signer.Follows base := by
  intro t
  cases t with
  | zero => simp [base, Signer.Allowed, Signer.before]
  | succ t => simp [base, Signer.Allowed]

theorem summary : Summarises base 1 R none :=
  ⟨by simp [recProj, R, Signer.before, base, Signer.update, Signer.rank, CommitSelection.lockOf], rfl,
   fun c hc => ⟨0, by omega, by simp [R] at hc; subst hc; simp [base]⟩, fun p hp => by simp [R] at hp⟩

/-- The `record_vote` input at `restart.rs:352`. -/
def restartInput : RecordInput := {uncheckedCommit with data := ⟨.prepare, 1, 2, 3, ⟨0, x⟩⟩, safety := some R}

def vote : OwnVote := ⟨restartInput.data, restartInput.memberIndex, 42⟩

theorem restoredVote : (recordVote restartInput).vote = some vote :=
  by rw [(resentVote restartInput R ⟨0, x⟩ 42 rfl rfl rfl rfl rfl).1]; rfl

theorem restored : Restored R (some vote) none :=
  ⟨fun v hv => by
    cases hv
    exact ⟨⟨0, x⟩, rfl, (resentVote restartInput R ⟨0, x⟩ 42 rfl rfl rfl rfl rfl).2⟩,
   fun p hp => by cases hp⟩

def σR : Sig := restoredSig R none (some vote) none

/-- `restore_round`'s signals for this record: it matches the tip, the key
signs, and the signed reservation is of the resumed view 0. -/
def signals : CompiledEnter.RestoreSignals :=
  {«matches» := true, signer := true, parentQC := false, proposal := none, prepare := some 0,
   timeout := none, lock := none, highTc := none, oldView := 0, setB := false, signedPrepare := true,
   builtTimeout := false, recordedVote := true, highAfterPrepare := false, voteLive := true,
   timeoutLive := false, commitLive := false}

/-- The compiled restoration writes, from the state `enter_height` leaves, give `σR`. -/
theorem restoredState (σ : Sig) (reset : σ.mine = {}) :
    (CompiledEnter.restoreOps signals).foldl (sigWrite R none (some vote) none) σ = σR := by
  rw [restore_from_entry R none (some vote) none σ signals rfl rfl reset]
  rfl

/-- `try_prepare` for `y` in view 0 against the restored state, with `mine`
cleared so that only the reservation conflict refuses it. -/
def conflictControls : PrepareInput :=
  {Instance.prepareControls with proposal := some (0, 9), mine := false}

def conflictBase : RecordInput :=
  {restartInput with execution := fun _ => some (some 0), resultOf := fun _ => 13}

/-- The compiled restore for the acknowledged record: R4 at tip 2. -/
def rec : CompiledRestore.Record RecordImage :=
  ⟨1, 2, 5, 3, none, none, none, none, none, none, R⟩

def core : CompiledRestore.CoreView RecordImage :=
  ⟨(), 1, 0, 3, ⟨2, fun _ => true⟩, 2, 0, 0, fun _ => some ⟨2, fun _ => true⟩,
   fun _ _ => true, fun _ _ => true, fun _ => true, fun _ => true, fun _ => true⟩

def decode : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record RecordImage)
  | 0 => .ok rec
  | n => .error (.decode n)

theorem restoreResume :
    CompiledRestore.restore core decode [5] [.present 0] (fun _ _ _ => .error (.other 0)) (fun _ => (0, none)) =
      [.setAbstain 0 0, .setUnanchored 0 false, .setRestore 0 (some rec), .enterHeight 3 true] := by
  rfl

theorem restartInstance :
    ∃ h rel, Trace (lost base 1) 1 σR h 2 σR rel ∧ Signer.Follows h ∧
      h 0 = .prepare 0 x ∧ h 1 = .idle ∧ (Event.prepare 0 x, 1) ∈ rel ∧
      (prepareStep (prepareFromRecord conflictControls conflictBase)).calls = [] ∧
      runPrepareCast conflictControls conflictBase = none ∧
      ¬ Signer.Allowed (Signer.before h 2) (.prepare 0 y) := by
  have tr := Trace.step (Trace.start (base := lost base 1) (cut := 1) (σ₀ := σR))
    (Seg.resendPrepare σR vote rfl)
  have r := crossCrash base_follows summary restored tr
  refine ⟨_, _, tr, r.1, ?_, ?_, ?_, by rfl, by rfl, ?_⟩
  · simp [appendAt, lost, base]
  · simp [appendAt]
  · simp [voteEvent, vote, restartInput]
  · rw [r.2.1]
    simp [σR, restoredSig, proj, R, Signer.Allowed, Signer.rank]

/-- The re-sent Prepare's event is the pre-crash one at index 0. -/
theorem resentIsPrecrash : ∃ t < 1, base t = voteEvent vote := by
  refine ⟨0, by omega, ?_⟩
  simp [base, voteEvent, vote, restartInput]

/-! ### Lost record -/

theorem restoreLost :
    CompiledRestore.restore core decode [5] [.absent] (fun _ _ _ => .error (.other 0)) (fun _ => (0, none)) =
      [.setAbstain 0 0, .setUnanchored 0 true, .setRestore 0 none, .localFault .recordMissing,
       .enterHeight 3 true] := by
  rfl

/-- At the anchored height the key has no pre-crash event (`Recovery.noRepeatAfterAnchor`);
the empty durable prefix matches the state restored from no record, and a fresh
Prepare `y` in view 0 is admissible and extends a following history. -/
theorem lostInstance :
    let σ := restoredSig {} none none none
    Matches (lost (fun _ => .idle) 0) 0 σ ∧ Signer.Allowed (proj σ) (.prepare 0 y) ∧
      Signer.Follows (appendAt (lost (fun _ => .idle) 0) 0 (.prepare 0 y)) := by
  intro σ
  have m := entry (base := fun _ => .idle) (d := 0) (R := {}) (tv := none) (vote := none) (bt := none)
    ⟨rfl, rfl, by simp, by simp⟩ ⟨by simp, by simp⟩
  refine ⟨m, by simp [σ, restoredSig, proj, Signer.Allowed, Signer.rank], ?_⟩
  intro t
  cases t with
  | zero => simp [appendAt, Signer.Allowed, Signer.before]
  | succ t => simp [appendAt, Signer.Allowed]

end Sumeragi.RestartSigning.Witness
