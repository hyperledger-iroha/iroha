import Sumeragi.CompiledExecQueueProgram

/-! Theorems about the compiled `ExecSched::done`, `commit`, `take_events` and
`new` (`CompiledExecQueueProgram`, generated from dev-profile MIR).

On a normal return `done` either leaves `commits` and `applied` unchanged and
appends only quiet events (never `BlockApplied`), or it publishes: the running
operation was `Commit`, the completion was `Committed(Ok cfg)`, `commits` had a
front job, that job is removed, `applied` becomes its header height and
exactly one `BlockApplied` carrying that job's height, block hash and header
is appended, preceded and followed by quiet events (the preceding ones are the
queue's `Work` report of the apply, §2.1). The summarised regions are oracle
values of the generated program; every statement here holds for every oracle.
-/
namespace Sumeragi.CompiledExecQueue

open CompiledExecQueueProgram

/-- The notice the compiled Committed arm builds for a job. -/
def appliedOf (x : Commit) (cfg : Nat) : Event :=
  .blockApplied x.block.header.height x.qc.blockHash x.block.header cfg

def Event.isApplied : Event → Bool
  | .blockApplied .. => true
  | _ => false

/-- The `BlockApplied` subsequence of an event list. -/
def applied (es : List Event) : List Event := es.filter Event.isApplied

@[simp] theorem applied_nil : applied [] = [] := rfl

@[simp] theorem applied_append (a b : List Event) : applied (a ++ b) = applied a ++ applied b := by
  simp [applied, List.filter_append]

@[simp] theorem applied_cons_ba (x : Commit) (cfg : Nat) (es : List Event) :
    applied (appliedOf x cfg :: es) = appliedOf x cfg :: applied es := by
  simp [applied, appliedOf, Event.isApplied]

@[simp] theorem applied_quiet (q : List Quiet) : applied (q.map Quiet.event) = [] := by
  induction q with
  | nil => rfl
  | cons x xs ih =>
    cases x <;> simp_all [applied, Quiet.event, Event.isApplied]

/-- A completion that leaves the queue and the watermark alone and pushes only
quiet events. -/
def Quietly (s s' : Sched) : Prop :=
  s'.commits = s.commits ∧ s'.applied = s.applied ∧
    ∃ q : List Quiet, s'.events = s.events ++ q.map Quiet.event

/-- A publishing completion for the front job `x` with configuration `cfg`. -/
structure Published (s : Sched) (d : Done) (s' : Sched) (r : Option UInt64) (x : Commit) (cfg : Nat) :
    Prop where
  running : s.running = some .commit
  completion : d = .committed (.ok cfg)
  front : s.commits.head? = some x
  popped : s'.commits = s.commits.tail
  watermark : s'.applied = x.block.header.height
  events : ∃ q₀ q : List Quiet,
    s'.events = s.events ++ q₀.map Quiet.event ++ appliedOf x cfg :: q.map Quiet.event
  returned : r = some x.block.header.height

/-- Every `.normal` result of `into_recovery_refusal` carries the completion
unchanged. -/
theorem intoRecoveryRefusal_cases (d : Done) :
    intoRecoveryRefusal d = .normal d ∨ ∃ owner, intoRecoveryRefusal d = .refused owner := by
  cases d <;> simp only [intoRecoveryRefusal] <;>
    (try (rename_i r; cases r with
      | ok _ => simp
      | error e => cases e <;> simp)) <;> simp

/-- Closes a summarised branch: queue and watermark untouched, quiet events only. -/
macro "finish_quiet" : tactic => `(tactic| first
  | exact Or.inl ⟨rfl, rfl, _, rfl⟩
  | exact Or.inl ⟨rfl, rfl, [], by simp⟩)

/-- The case split of one compiled `done` call on a normal return. -/
theorem done_cases {o : Oracle} {s : Sched} {now : UInt64} {d : Done} {s' : Sched} {r : Option UInt64}
    (h : done o s now d = some (s', r)) :
    Quietly s s' ∨ ∃ x cfg, Published s d s' r x cfg := by
  unfold done at h
  rcases hrun : s.running with _ | run <;> simp only [hrun] at h <;>
    rcases intoRecoveryRefusal_cases d with hn | ⟨w, hn⟩ <;> simp only [hn] at h
  all_goals try simp only [Option.some.injEq, Prod.mk.injEq] at h
  all_goals try obtain ⟨rfl, rfl⟩ := h
  all_goals try finish_quiet
  cases run <;> simp only at h
  all_goals try simp only [Option.some.injEq, Prod.mk.injEq] at h
  all_goals try obtain ⟨rfl, rfl⟩ := h
  all_goals try finish_quiet
  cases d <;> simp only at h
  all_goals try simp only [Option.some.injEq, Prod.mk.injEq] at h
  all_goals try obtain ⟨rfl, rfl⟩ := h
  all_goals try finish_quiet
  rename_i result
  cases result with
  | error e =>
    simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    finish_quiet
  | ok cfg =>
    rcases hc : s.commits with _ | ⟨x, rest⟩ <;> simp only [hc] at h <;>
      simp only [Option.some.injEq, Prod.mk.injEq] at h <;> obtain ⟨rfl, rfl⟩ := h
    · exact Or.inl ⟨hc.symm, rfl, _, rfl⟩
    · refine Or.inr ⟨x, cfg, hrun, rfl, by simp [hc], by simp [hc], rfl, ⟨?l₀, ?l, ?_⟩, rfl⟩
      rotate_left 2
      simp only [appliedOf, List.append_assoc, List.cons_append, List.nil_append,
        ← List.map_append]
      rfl

/-- The notice subsequence after a publishing completion. -/
theorem Published.applied {s s' : Sched} {d r x cfg} (p : Published s d s' r x cfg) :
    applied s'.events = applied s.events ++ [appliedOf x cfg] := by
  obtain ⟨q₀, q, ev⟩ := p.events
  rw [ev, applied_append, applied_append, applied_quiet, applied_cons_ba, applied_quiet,
    List.append_nil]

theorem Quietly.applied {s s' : Sched} (p : Quietly s s') : applied s'.events = applied s.events := by
  obtain ⟨_, _, q, ev⟩ := p
  rw [ev, applied_append, applied_quiet, List.append_nil]

/-- (1) At most one notice, only on `(Commit, Committed(Ok _))` with a front job. -/
theorem atMostOne {o s now d s' r} (h : done o s now d = some (s', r)) :
    applied s'.events = applied s.events ∨
      ∃ x cfg, s.running = some .commit ∧ d = .committed (.ok cfg) ∧ s.commits.head? = some x ∧
        applied s'.events = applied s.events ++ [appliedOf x cfg] := by
  rcases done_cases h with q | ⟨x, cfg, p⟩
  · exact Or.inl q.applied
  · exact Or.inr ⟨x, cfg, p.running, p.completion, p.front, p.applied⟩

/-- (2) The notice carries the popped front job's height, hash and header, and
`applied` becomes that height. -/
theorem noticeOfFront {o s now d s' r} (h : done o s now d = some (s', r)) {e : Event}
    (fresh : applied s'.events = applied s.events ++ [e]) :
    ∃ x cfg rest, s.commits = x :: rest ∧ s'.commits = rest ∧ e = appliedOf x cfg ∧
      s'.applied = x.block.header.height := by
  rcases done_cases h with q | ⟨x, cfg, p⟩
  · rw [q.applied] at fresh
    exact absurd (congrArg List.length fresh) (by simp)
  · rw [p.applied] at fresh
    have he : appliedOf x cfg = e := List.append_cancel_left fresh |> List.singleton_inj.mp
    cases hc : s.commits with
    | nil => have := p.front; rw [hc] at this; contradiction
    | cons y rest =>
      have := p.front
      rw [hc] at this
      cases this
      exact ⟨x, cfg, rest, rfl, by rw [p.popped, hc]; rfl, he.symm, p.watermark⟩

/-- (3) The front job is removed exactly on publication; every other normal
return, failed or deferred, leaves `commits` unchanged. -/
theorem frontKept {o s now d s' r} (h : done o s now d = some (s', r))
    (unpublished : applied s'.events = applied s.events) : s'.commits = s.commits := by
  rcases done_cases h with q | ⟨x, cfg, p⟩
  · exact q.1
  · rw [p.applied] at unpublished
    exact absurd (congrArg List.length unpublished) (by simp)

theorem frontKeptUnless {o s now d s' r} (h : done o s now d = some (s', r))
    (other : s.running ≠ some .commit ∨ ∀ cfg, d ≠ .committed (.ok cfg)) : s'.commits = s.commits := by
  rcases done_cases h with ⟨same, _, _⟩ | ⟨x, cfg, p⟩
  · exact same
  · rcases other with run | done
    · exact absurd p.running run
    · exact absurd p.completion (done cfg)

/-- `ExecSched::commit` appends the job unless the scheduler halted. -/
theorem commit_eq (s : Sched) (block : Body) (qc : Qc) :
    commit s block qc = some (if s.halted.isSome then s else
      {s with commits := s.commits ++ [{ block, qc }]}) := by
  unfold commit
  cases hh : s.halted.isSome <;> rfl

/-- `ExecSched::take_events` returns the vector in order and leaves it empty. -/
theorem takeEvents_eq (s : Sched) : takeEvents s = ({s with events := []}, s.events) := rfl

/-- `ExecSched::new` starts with no events and no commit jobs. -/
theorem new_empty (a : UInt64) : (new a).events = [] ∧ (new a).commits = [] ∧ (new a).applied = a :=
  ⟨rfl, rfl, rfl⟩

end Sumeragi.CompiledExecQueue
