import Sumeragi.InputProgram
import Sumeragi.DriverFeedback

/-! Correspondence of the rustc input-selection program and the O5 selector
used by the application and committee timing proofs. -/
namespace Sumeragi.InputMachine

/-- All local and ingress contents, wakeups and clock samples, including the
saturated sentinel. Ordered calls and the complete residual queues are equal. -/
theorem compiled (sample wake : Nat) (s : State) :
    program.run sample wake s {} = expected sample wake s := by
  rcases s with ⟨old,localEvents,ingress⟩
  by_cases due : wake ≤ sample <;>
    cases localEvents <;> cases ingress <;> simp [program,Code.run,expected,Word.get,Compare.eval,Part.get,record,due] <;> rfl

theorem compiledSelection (core : DriverTick.Core) (s : State) (now : DriverTick.Millis) :
    (program.run now.val (DriverTick.coreWakeup core) s {}).selection = DriverTick.nextInput core s.queues now := by
  rw [compiled,expected_selection]

/-- A dispatched worker notice originated at the head of this FIFO. The
compiled control flow records the clock, reads the wakeup and pops the local
event. The ingress queue and all original peer/message pairs survive. -/
theorem noticeSelected {q : DriverFeedback.Queue} {t : DriverFeedback.Turn} {e : CommitApply.Event}
    (hit : (DriverFeedback.select q t).1 = .notice e) (old : Nat) (ingress : List (Nat × Nat)) :
    q.pending = .worker e :: (DriverFeedback.select q t).2.pending ∧
    program.run t.now.val (DriverTick.coreWakeup ⟨q.halted,t.deadlines⟩)
      ⟨old,List.range q.pending.length,ingress⟩ {} =
      ⟨⟨t.now.val,(List.range q.pending.length).tail,ingress⟩,some (.localEvent 0),
        [.sampleClock,.readWake,.pollLocal]⟩ := by
  obtain ⟨_,head⟩ := DriverFeedback.selectedOrigin hit
  refine ⟨head,?_⟩
  have early : ¬DriverTick.coreWakeup ⟨q.halted,t.deadlines⟩ ≤ t.now.val := by
    intro due
    simp only [DriverFeedback.select,(DriverTick.selectsTimer _ _ _).mpr due] at hit
    split at hit <;> contradiction
  rw [compiled]
  generalize size : q.pending.length = n
  have pos : 0 < n := by rw [← size,head]; simp
  cases n with
  | zero => contradiction
  | succ n => simp [expected,early,List.range_succ_eq_map]

/-- The admitted Event enters Core at the sampled clock. Exactly one routing
call receives the complete correlated result in its returned order. -/
theorem compiledHandle {E A : Type} (old now applied : Nat) (event accepted : E)
    (admit : Nat → E → Option E) (reduce : Nat → E → List A)
    (ok : admit applied event = some accepted) :
    runHandle handleProgram old now applied event admit reduce =
      (now, [.store now, .readApplied applied, .admit applied event,
             .reduce now accepted, .route (reduce now accepted)]) := by
  simp [runHandle, handleProgram, runHandle.walk, ok, handleCall]

/-- A refusal returns after the clock sample and admission check. -/
theorem compiledRefusal {E A : Type} (old now applied : Nat) (event : E)
    (admit : Nat → E → Option E) (reduce : Nat → E → List A)
    (refused : admit applied event = none) :
    runHandle handleProgram old now applied event admit reduce =
      (now, [.store now, .readApplied applied, .admit applied event]) := by
  simp [runHandle, handleProgram, runHandle.walk, refused, handleCall]

end Sumeragi.InputMachine
