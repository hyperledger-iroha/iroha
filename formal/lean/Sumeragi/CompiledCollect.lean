import Sumeragi.CompiledCollectProgram
import Sumeragi.CompiledExecQueue
import Sumeragi.DriverFeedback

/-! Theorems about the compiled `Kernel::collect` (`CompiledCollectProgram`).

`collect` drains the event vector with the compiled `take_events` and appends
every drained event to `local` in order, unchanged, except
`PublicationRecoveryRequired`, which enters the Core at once. The nested
`Kernel::route` of that branch is a summarised region of the generated program:
it adds only quiet local answers and leaves a quiet event vector, appends
commit jobs and never touches `applied`.

`DriverFeedback.collect` models the same loop without the nested route's local
answers. When no drained event is a recovery the two agree exactly; in general
they agree on the `BlockApplied` subsequence, which is what the notice origin
needs. -/
namespace Sumeragi.CompiledCollect

open CompiledExecQueueProgram CompiledCollectProgram CompiledExecQueue

/-- Events of the compiled program (not `Sumeragi.Event`). -/
abbrev Ev := CompiledExecQueueProgram.Event

def isRecovery : Ev → Bool
  | .recovery _ => true
  | _ => false

/-- The effect of the compiled loop over `items` on the modelled kernel. -/
structure Moved (items : List Ev) (k k' : Kernel) : Prop where
  notices : applied k'.localQueue = applied k.localQueue ++ applied items
  watermark : k'.exec.applied = k.exec.applied
  enqueued : ∃ more, k'.exec.commits = k.exec.commits ++ more
  grows : ∃ added, k'.localQueue = k.localQueue ++ added
  quiet : applied k.exec.events = [] → applied k'.exec.events = []
  exact : (∀ e ∈ items, isRecovery e = false) → k'.localQueue = k.localQueue ++ items ∧ k'.exec = k.exec

private theorem moved_nil (k : Kernel) : Moved [] k k :=
  ⟨by simp, rfl, ⟨[], by simp⟩, ⟨[], by simp⟩, id, fun _ => ⟨by simp, rfl⟩⟩

/-- One appended event followed by the rest of the loop. -/
private theorem moved_push {e : Ev} {rest : List Ev} {k k' : Kernel}
    (ih : Moved rest { exec := k.exec, localQueue := k.localQueue ++ [e] } k') (plain : isRecovery e = false) :
    Moved (e :: rest) k k' := by
  obtain ⟨n, w, ⟨more, c⟩, ⟨added, g⟩, q, x⟩ := ih
  refine ⟨?_, w, ⟨more, c⟩, ⟨e :: added, by simp [g]⟩, q, fun none => ?_⟩
  · rw [n]
    simp only [applied_append]
    cases e <;> simp [applied, CompiledExecQueue.Event.isApplied]
  · obtain ⟨l, ex⟩ := x (fun y hy => none y (List.mem_cons_of_mem _ hy))
    exact ⟨by simp [l], ex⟩

@[simp] private theorem applied_recovery (height : UInt64) (rest : List Ev) :
    applied (.recovery height :: rest) = applied rest := by
  simp [applied, CompiledExecQueue.Event.isApplied]

theorem loop_moved (o : CompiledCollectProgram.Oracle) :
    ∀ (items : List Ev) (k k' : Kernel), collectLoop o items k = some k' → Moved items k k'
  | [], k, k', h => by
    rw [collectLoop.eq_1] at h
    simp only [Option.some.injEq] at h
    subst h
    exact moved_nil k
  | e :: rest, k, k', h => by
    cases e with
    | blockApplied height hash header cfg =>
      simp only [collectLoop] at h
      exact moved_push (loop_moved o rest _ k' h) rfl
    | other t i =>
      simp only [collectLoop] at h
      exact moved_push (loop_moved o rest _ k' h) rfl
    | recovery height =>
      simp only [collectLoop] at h
      obtain ⟨n, w, ⟨more, c⟩, ⟨added, g⟩, q, _⟩ := loop_moved o rest _ k' h
      dsimp only at n w c g q
      refine ⟨?_, w, ⟨_, c.trans (List.append_assoc _ _ _)⟩, ⟨_, g.trans (List.append_assoc _ _ _)⟩,
        fun _ => q (applied_quiet _), fun none => ?_⟩
      · rw [n, applied_append, applied_quiet, List.append_nil, applied_recovery]
      · exact absurd (none _ List.mem_cons_self) (by simp [isRecovery])

/-- `Kernel::collect`: the notices of `local` grow by exactly the drained
notices, in order; the event vector keeps no notice; `applied` is unchanged
and commit jobs are only appended. -/
theorem collect_moved {o : CompiledCollectProgram.Oracle} {k k' : Kernel} (h : collect o k = some k') :
    applied k'.localQueue = applied k.localQueue ++ applied k.exec.events ∧
      applied k'.exec.events = [] ∧ k'.exec.applied = k.exec.applied ∧
      (∃ more, k'.exec.commits = k.exec.commits ++ more) ∧
      ∃ added, k'.localQueue = k.localQueue ++ added := by
  have m := loop_moved o _ _ _ h
  exact ⟨m.notices, m.quiet rfl, m.watermark, m.enqueued, m.grows⟩

/-- Without a drained recovery event, `collect` appends the drained vector to
`local` unchanged and empties it. -/
theorem collect_exact {o : CompiledCollectProgram.Oracle} {k k' : Kernel} (h : collect o k = some k')
    (none : ∀ e ∈ k.exec.events, isRecovery e = false) :
    k'.localQueue = k.localQueue ++ k.exec.events ∧ k'.exec = {k.exec with events := []} :=
  (loop_moved o _ _ _ h).exact none

/-- The worker items of `DriverFeedback` for compiled events. -/
def enc : Ev → DriverFeedback.Item
  | .blockApplied height hash header cfg => .worker (.blockApplied height hash header.id cfg)
  | .recovery height => .worker (.recovery height)
  | .other _ id => .other id

def isNotice : DriverFeedback.Item → Bool
  | .worker (.blockApplied ..) => true
  | _ => false

theorem notices_enc (l : List Ev) : (l.map enc).filter isNotice = (applied l).map enc := by
  induction l with
  | nil => rfl
  | cons e es ih => cases e <;> simp_all [enc, isNotice, applied, CompiledExecQueue.Event.isApplied]

private theorem immediate_enc (e : Ev) : DriverFeedback.immediate (enc e) = isRecovery e := by
  cases e <;> rfl

/-- Exact refinement of `DriverFeedback.collect` when no drained event is a
recovery event. -/
theorem refines_exact {o : CompiledCollectProgram.Oracle} {k k' : Kernel} (h : collect o k = some k') (halted : Bool)
    (none : ∀ e ∈ k.exec.events, isRecovery e = false) :
    k'.localQueue.map enc =
      (DriverFeedback.collect ⟨halted, k.localQueue.map enc⟩ (k.exec.events.map enc)).pending := by
  rw [DriverFeedback.collected, (collect_exact h none).1]
  simp only [List.map_append, List.append_cancel_left_eq]
  symm
  rw [List.filter_eq_self]
  intro x hx
  obtain ⟨e, he, rfl⟩ := List.mem_map.mp hx
  simp [immediate_enc, none e he]

/-- In general the compiled loop and `DriverFeedback.collect` agree on the
notice subsequence; the compiled loop also carries the quiet local answers of
the nested route, which the model drops. -/
theorem refines_notices {o : CompiledCollectProgram.Oracle} {k k' : Kernel} (h : collect o k = some k') (halted : Bool) :
    (k'.localQueue.map enc).filter isNotice =
      ((DriverFeedback.collect ⟨halted, k.localQueue.map enc⟩ (k.exec.events.map enc)).pending).filter
        isNotice := by
  rw [DriverFeedback.collected, notices_enc, (collect_moved h).1]
  simp only [List.map_append, List.filter_append, notices_enc]
  congr 1
  rw [List.filter_filter]
  have : ∀ x, (isNotice x && !DriverFeedback.immediate x) = isNotice x := by
    intro x
    rcases x with ⟨_ | _ | _⟩ | _ <;> rfl
  simp only [this, notices_enc]

end Sumeragi.CompiledCollect
