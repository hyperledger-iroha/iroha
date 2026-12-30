import Sumeragi.CompiledCommitStageProgram
import Sumeragi.CompiledExecQueue

/-! Theorems about the compiled commit-stage program
(`CompiledCommitStageProgram`, generated from dev-profile MIR): `ExecSched::done`
and `ExecSched::commit_step` with the stage cursor (`stage`, `appended`).

* `commitStep_eq`: `commit_step` names the front job and issues `Prepare`,
  `Append` or `Commit` exactly when `stage` is `Fresh`, `Prepared` or
  `Appended`; with no job it changes nothing.
* `done_effect`: every normal return of `done` is one of five stage effects:
  no stage change (a quiet completion), a matching `Prepared(Ok(Some r))` of
  the front job (stage becomes `Prepared`, or `Appended` when the append was
  already durable), a durable `Appended`, a retried `Committed(Err)`
  (stage back to `Fresh`, the append kept), or a publication (the old
  `Published` predicate on the stage-free projection, stage reset).
* `SInv` (the stage invariant) holds from `ExecSched::new` and is kept by
  `commit`, by `commit_step` behind the guard of `next`, and by `done` when the
  summarised regions never store a stage operation in `running`
  (`StageFree`). Under it `(Commit, Committed(Ok))` always finds a front job
  and publishes it (`committedOk_publishes`).
* `done_old`: on a publication the old queue program returns the same
  projected state, so a stage run projects onto the old `Call`s.

Every statement holds for every oracle unless `StageFree` is assumed. -/
namespace Sumeragi.CompiledCommitStage

open CompiledExecQueueProgram (Running Commit Done Oracle Quiet Event Qc PubError Body)
open CompiledCommitStageProgram
open CompiledExecQueue (Quietly Published appliedOf)

/-- The stage-free projection onto the old queue program's state. -/
def base (s : Sched) : CompiledExecQueueProgram.Sched :=
  ⟨s.running, s.commits, s.applied, s.halted, s.events⟩

/-- The job an operation names. -/
def _root_.Sumeragi.CompiledCommitStageProgram.Op.job : Op → Commit
  | .prepare c | .append c | .commit c => c

/-- The `running` value `commit_step` stores for a stage. -/
def _root_.Sumeragi.CompiledCommitStageProgram.Stage.running : Stage → Running
  | .fresh => .prepare
  | .prepared => .append
  | .appended => .commit

/-- The operation `commit_step` issues for a stage and job. -/
def _root_.Sumeragi.CompiledCommitStageProgram.Stage.op : Stage → Commit → Op
  | .fresh, c => .prepare c
  | .prepared, c => .append c
  | .appended, c => .commit c

theorem Stage.op_job (st : Stage) (c : Commit) : (st.op c).job = c := by
  cases st <;> rfl

/-- A commit-stage operation in `running`. -/
def isStage : Option Running → Bool
  | some .prepare | some .append | some .commit => true
  | _ => false

@[simp] theorem isStage_running (st : Stage) : isStage (some st.running) = true := by
  cases st <;> rfl

/-- The summarised regions of `done` never store a commit-stage operation in
`running` (hypothesis on the oracle). Checked in the generator over the slice:
`Running::Prepare`, `Append` and `Commit` are constructed only in
`commit_step`, which only `next` calls, and only `done` moves `running` out;
the restores of a mismatched answer are compiled exactly. -/
def StageFree (o : Oracle) : Prop := ∀ n, isStage (o.running n) = false

/-! ### `commit_step` -/

/-- `commit_step`: the front job, the operation of the current stage. -/
theorem commitStep_eq (s : Sched) :
    commitStep s = match s.commits with
      | [] => some (s, none)
      | c :: _ => some ({s with running := some s.stage.running}, some (s.stage.op c)) := by
  unfold commitStep
  rcases hc : s.commits with _ | ⟨c, rest⟩
  · rfl
  · rcases hs : s.stage <;> rfl

/-- The operation issued names the front job, and its kind is fixed by the
stage: `Prepare` for `Fresh`, `Append` for `Prepared`, `Commit` for `Appended`. -/
theorem commitStep_issues {s s' : Sched} {op : Op} (h : commitStep s = some (s', some op)) :
    ∃ rest, s.commits = op.job :: rest ∧ op = s.stage.op op.job ∧
      s' = {s with running := some s.stage.running} := by
  rw [commitStep_eq] at h
  rcases hc : s.commits with _ | ⟨c, rest⟩ <;> rw [hc] at h
  · simp at h
  · simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    exact ⟨rest, by rw [Stage.op_job], by rw [Stage.op_job], rfl⟩

theorem commitStep_none {s s' : Sched} (h : commitStep s = some (s', none)) :
    s.commits = [] ∧ s' = s := by
  rw [commitStep_eq] at h
  rcases hc : s.commits with _ | ⟨c, rest⟩ <;> rw [hc] at h
  · simp only [Option.some.injEq, Prod.mk.injEq] at h
    exact ⟨rfl, h.1.symm⟩
  · simp at h

/-! ### `done` -/

/-- The stage effect of one normal return of `done`. -/
inductive Effect where
  | none
  | prepared (x : Commit)
  | durable
  | retried
  | published (x : Commit) (cfg : Nat)

/-- What `done` did, by effect. -/
def Spec (res : Qc → Nat) (o : Oracle) (s : Sched) (d : Done) (s' : Sched) (r : Option UInt64) :
    Effect → Prop
  | .none => Quietly (base s) (base s') ∧ s'.stage = s.stage ∧ s'.appended = s.appended ∧
      (s'.running = none ∨ s'.running = s.running ∨ ∃ n, s'.running = o.running n)
  | .prepared x => Quietly (base s) (base s') ∧ s.running = some .prepare ∧
      s.commits.head? = some x ∧ d = .prepared (.ok (some (res x.qc))) ∧
      s'.stage = (if s.appended then .appended else .prepared) ∧ s'.appended = s.appended ∧
      s'.running = none ∧ s'.halted = s.halted
  | .durable => Quietly (base s) (base s') ∧ s.running = some .append ∧ d = .appended true ∧
      s'.stage = .appended ∧ s'.appended = true ∧ s'.running = none ∧ s'.halted = s.halted
  | .retried => Quietly (base s) (base s') ∧ s.running = some .commit ∧
      (d = .committed (.error .retryable) ∨ d = .committed (.error .deferred)) ∧
      s'.stage = .fresh ∧ s'.appended = s.appended ∧ s'.running = none ∧ s'.halted = s.halted
  | .published x cfg => Published (base s) d (base s') r x cfg ∧ s'.stage = .fresh ∧
      s'.appended = false ∧ s'.running = none ∧ s'.halted = s.halted

theorem normal_eq {d x : Done} (h : CompiledExecQueueProgram.intoRecoveryRefusal d = .normal x) :
    x = d := by
  rcases CompiledExecQueue.intoRecoveryRefusal_cases d with hn | ⟨w, hn⟩ <;> rw [hn] at h
  · cases h; rfl
  · cases h

/-- Closes a leaf of `done` that does not touch the stage cursor. -/
macro "quiet_leaf" : tactic => `(tactic| first
  | exact ⟨.none, ⟨rfl, rfl, _, rfl⟩, rfl, rfl, Or.inl rfl⟩
  | exact ⟨.none, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, rfl, rfl, Or.inl rfl⟩
  | exact ⟨.none, ⟨rfl, rfl, _, rfl⟩, rfl, rfl, Or.inr (Or.inr ⟨_, rfl⟩)⟩
  | exact ⟨.none, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, rfl, rfl, Or.inr (Or.inr ⟨_, rfl⟩)⟩
  | exact ⟨.none, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, rfl, rfl, Or.inr (Or.inl (Eq.symm ‹_›))⟩)

/-- Every normal return of the compiled `done` is one of the five effects. -/
theorem done_effect {res : Qc → Nat} {o : Oracle} {s : Sched} {now : UInt64} {d : Done}
    {s' : Sched} {r : Option UInt64} (h : done res o s now d = some (s', r)) :
    ∃ e, Spec res o s d s' r e := by
  unfold done at h
  repeat' split at h
  all_goals simp only [Option.some.injEq, Prod.mk.injEq] at h
  all_goals try obtain ⟨rfl, rfl⟩ := h
  all_goals try quiet_leaf
  -- the five leaves that touch the stage cursor or `commits`
  · rename_i _ _ _ hrun _ _ c _ hc _ _ v hd _ hv _ ha
    obtain rfl := of_decide_eq_true hv
    exact ⟨.prepared c, ⟨rfl, rfl, _, rfl⟩, hrun, by simp [hc], (normal_eq hd).symm, by simp [ha],
      rfl, rfl, rfl⟩
  · rename_i _ _ _ hrun _ _ c _ hc _ _ v hd _ hv _ ha
    obtain rfl := of_decide_eq_true hv
    exact ⟨.prepared c, ⟨rfl, rfl, _, rfl⟩, hrun, by simp [hc], (normal_eq hd).symm, by simp [ha],
      rfl, rfl, rfl⟩
  · rename_i _ _ _ hrun _ _ hd
    exact ⟨.durable, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, hrun, (normal_eq hd).symm,
      rfl, rfl, rfl, rfl⟩
  · rename_i _ _ _ hrun _ _ _ hd _ hc
    exact ⟨.none, ⟨hc.symm, rfl, [], (List.append_nil _).symm⟩, rfl, rfl, Or.inl rfl⟩
  · rename_i _ _ _ hrun _ _ cfg hd _ c _ hc
    refine ⟨.published c cfg, ⟨hrun, (normal_eq hd).symm, by simp [base, hc], by simp [base, hc],
      rfl, ⟨o.quiet 207 ++ o.quiet 223, ?_⟩, rfl⟩, rfl, rfl, rfl, rfl⟩
    simp only [base, appliedOf, List.append_assoc, List.cons_append, List.nil_append, List.map_append]
  · rename_i _ _ _ hrun _ _ _ hd
    exact ⟨.retried, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, hrun, Or.inl (normal_eq hd).symm,
      rfl, rfl, rfl, rfl⟩
  · rename_i _ _ _ hrun _ _ _ hd
    exact ⟨.retried, ⟨rfl, rfl, [], (List.append_nil _).symm⟩, hrun, Or.inr (normal_eq hd).symm,
      rfl, rfl, rfl, rfl⟩

/-- On a publication the old queue program (`CompiledExecQueueProgram.done`,
same oracle) returns the same projected state and value. -/
theorem done_old {res : Qc → Nat} {o : Oracle} {s : Sched} {now : UInt64} {d : Done} {s' : Sched}
    {r : Option UInt64} {x : Commit} {cfg : Nat} (h : done res o s now d = some (s', r))
    (p : Published (base s) d (base s') r x cfg) :
    CompiledExecQueueProgram.done o (base s) now d = some (base s', r) := by
  have hrun : s.running = some .commit := p.running
  have hd := p.completion
  subst hd
  rcases hc : s.commits with _ | ⟨y, rest⟩
  · have := p.front
    simp [base, hc] at this
  · unfold done at h
    unfold CompiledExecQueueProgram.done
    simp only [base, hrun, hc, CompiledExecQueueProgram.intoRecoveryRefusal, Option.some.injEq,
      Prod.mk.injEq] at h ⊢
    obtain ⟨rfl, rfl⟩ := h
    exact ⟨rfl, rfl⟩

/-- `ExecSched::commit` appends the job unless halted; the stage cursor is untouched. -/
theorem commit_eq (s : Sched) (block : Body) (qc : Qc) :
    commit s block qc = some (if s.halted.isSome then s else
      {s with commits := s.commits ++ [{ block, qc }]}) := by
  unfold commit
  cases hh : s.halted.isSome <;> rfl

theorem commit_base {s s' : Sched} {block : Body} {qc : Qc} (h : commit s block qc = some s') :
    CompiledExecQueueProgram.commit (base s) block qc = some (base s') ∧
      s'.stage = s.stage ∧ s'.appended = s.appended ∧ s'.running = s.running := by
  rw [commit_eq, Option.some.injEq] at h
  subst h
  rw [CompiledExecQueue.commit_eq]
  cases hh : s.halted.isSome <;> simp [base, hh]

theorem takeEvents_eq (s : Sched) : takeEvents s = ({s with events := []}, s.events) := rfl

theorem new_fresh (a : UInt64) :
    base (new a) = CompiledExecQueueProgram.new a ∧ (new a).stage = .fresh ∧ (new a).appended = false :=
  ⟨rfl, rfl, rfl⟩

/-! ### The stage invariant -/

/-- A stage operation in `running` is the operation of the current stage and
has a front job; `Appended` implies a durable append, `Prepared` implies none;
with no job the cursor is reset. -/
structure SInv (s : Sched) : Prop where
  stage : isStage s.running = true → s.commits ≠ [] ∧ s.running = some s.stage.running
  appended : s.stage = .appended → s.appended = true
  prepared : s.stage = .prepared → s.appended = false
  empty : s.commits = [] → s.stage = .fresh ∧ s.appended = false

theorem new_sinv (a : UInt64) : SInv (new a) :=
  ⟨(fun h => by simp [new, isStage] at h), (fun h => by cases h), (fun h => by cases h), fun _ => ⟨rfl, rfl⟩⟩

theorem SInv.commit {s s' : Sched} {block : Body} {qc : Qc} (inv : SInv s)
    (h : commit s block qc = some s') : SInv s' := by
  rw [commit_eq, Option.some.injEq] at h
  subst h
  cases hh : s.halted.isSome
  · obtain ⟨st, ap, pr, em⟩ := inv
    refine ⟨fun hs => ⟨by simp, (st hs).2⟩, ap, pr, (fun he => by simp at he)⟩
  · simpa [hh] using inv

/-- `commit_step` keeps the invariant (it overwrites `running`; `next` calls it
only when `running` is empty). -/
theorem SInv.commitStep {s s' : Sched} {op : Option Op} (inv : SInv s)
    (h : CompiledCommitStageProgram.commitStep s = some (s', op)) : SInv s' := by
  rw [commitStep_eq] at h
  rcases hc : s.commits with _ | ⟨c, rest⟩ <;> rw [hc] at h <;>
    simp only [Option.some.injEq, Prod.mk.injEq] at h <;> obtain ⟨rfl, rfl⟩ := h
  · exact inv
  · obtain ⟨_, ap, pr, em⟩ := inv
    exact ⟨fun _ => ⟨by simp, rfl⟩, ap, pr, (fun he => by simp at he)⟩

theorem SInv.done {res : Qc → Nat} {o : Oracle} {s : Sched} {now : UInt64} {d : Done} {s' : Sched}
    {r : Option UInt64} (inv : SInv s) (free : StageFree o) (h : done res o s now d = some (s', r)) :
    SInv s' := by
  obtain ⟨st, ap, pr, em⟩ := inv
  obtain ⟨e, spec⟩ := done_effect h
  cases e with
  | none =>
    obtain ⟨⟨cm, _, _⟩, hs, ha, run⟩ := spec
    have cm' : s'.commits = s.commits := cm
    refine ⟨fun hst => ?_, by rw [hs, ha]; exact ap, by rw [hs, ha]; exact pr,
      by rw [cm', hs, ha]; exact em⟩
    rw [cm', hs]
    rcases run with rn | rn | ⟨n, rn⟩ <;> rw [rn] at hst ⊢
    · simp [isStage] at hst
    · exact st hst
    · rw [free n] at hst; cases hst
  | prepared x =>
    obtain ⟨⟨cm, _, _⟩, _, front, _, hs, ha, rn, _⟩ := spec
    have cm' : s'.commits = s.commits := cm
    refine ⟨(fun hst => by rw [rn] at hst; simp [isStage] at hst), (fun h' => ?_), (fun h' => ?_),
      (fun h' => ?_)⟩
    · rw [hs] at h'; rw [ha]; cases hap : s.appended <;> simp_all
    · rw [hs] at h'; rw [ha]; cases hap : s.appended <;> simp_all
    · rw [cm'] at h'; rw [h'] at front; cases front
  | durable =>
    obtain ⟨⟨cm, _, _⟩, hr, _, hs, ha, rn, _⟩ := spec
    have cm' : s'.commits = s.commits := cm
    have ne := (st (by rw [hr]; rfl)).1
    refine ⟨(fun hst => by rw [rn] at hst; simp [isStage] at hst), (fun _ => ha),
      (fun h' => by rw [hs] at h'; cases h'), (fun h' => absurd (cm' ▸ h') ne)⟩
  | retried =>
    obtain ⟨⟨cm, _, _⟩, hr, _, hs, ha, rn, _⟩ := spec
    have cm' : s'.commits = s.commits := cm
    have ne := (st (by rw [hr]; rfl)).1
    refine ⟨(fun hst => by rw [rn] at hst; simp [isStage] at hst), (fun h' => by rw [hs] at h'; cases h'),
      (fun h' => by rw [hs] at h'; cases h'), (fun h' => absurd (cm' ▸ h') ne)⟩
  | published x cfg =>
    obtain ⟨_, hs, ha, rn, _⟩ := spec
    exact ⟨(fun hst => by rw [rn] at hst; simp [isStage] at hst), (fun h' => by rw [hs] at h'; cases h'),
      (fun h' => by rw [hs] at h'; cases h'), fun _ => ⟨hs, ha⟩⟩

/-- Remark 1.4 of `reports/notice.md` as a theorem: in a state satisfying the
stage invariant, `(Commit, Committed(Ok cfg))` always finds a front job, so
the compiled branch with empty `commits` is unreachable and the call is a
publication of the front job. -/
theorem committedOk_publishes {res : Qc → Nat} {o : Oracle} {s : Sched} {now : UInt64} {cfg : Nat}
    {s' : Sched} {r : Option UInt64} (inv : SInv s) (hrun : s.running = some .commit)
    (h : done res o s now (.committed (.ok cfg)) = some (s', r)) :
    ∃ x, s.commits.head? = some x ∧ Published (base s) (.committed (.ok cfg)) (base s') r x cfg ∧
      s'.stage = .fresh ∧ s'.appended = false := by
  have ne := (inv.stage (by rw [hrun]; rfl)).1
  rcases hc : s.commits with _ | ⟨x, rest⟩
  · exact absurd hc ne
  · obtain ⟨e, spec⟩ := done_effect h
    cases e with
    | none =>
      obtain ⟨⟨cm, _, _⟩, _, _, _⟩ := spec
      unfold done at h
      simp only [hrun, hc, CompiledExecQueueProgram.intoRecoveryRefusal, Option.some.injEq,
        Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      simp [base, hc] at cm
    | prepared y => exact absurd spec.2.1 (by rw [hrun]; simp)
    | durable => exact absurd spec.2.1 (by rw [hrun]; simp)
    | retried =>
      rcases spec.2.2.1 with hd | hd <;> cases hd
    | published y cfg' =>
      obtain ⟨p, hs, ha, _⟩ := spec
      have := p.completion
      cases this
      exact ⟨y, by rw [← hc]; exact p.front, p, hs, ha⟩

end Sumeragi.CompiledCommitStage
