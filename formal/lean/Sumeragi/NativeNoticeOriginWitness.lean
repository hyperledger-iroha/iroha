import Sumeragi.NativeNoticeOrigin
import Sumeragi.NativeNoticeStages

/-! Satisfiable instances of `NativeNoticeOrigin` over the generated programs.

Both runs start from the compiled `ExecSched::new` (`start 0`) and use the
compiled `commit`, `done` and `collect`. In `twoJobs` and `retriedAppend` the
stages issued by `commit_step` appear as `other` steps that set `running`;
`twoJobsStaged` and `retriedAppendStaged` are the same runs over
`NativeNoticeStages.SRun`, with the compiled `commit_step` and the compiled
stage `done`, and the scheduler prefix of each publication derived from the
run. The oracles say that every summarised region of `done` leaves `running`,
`halted` and the return value empty and pushes nothing, and that no recovery
event is drained. -/
namespace Sumeragi.NativeNoticeOriginWitness

open CompiledExecQueueProgram (Commit Running)
open CompiledExecQueue (applied appliedOf)
open NativeNoticeOrigin

/-- Summarised regions of `done` set nothing and push nothing. -/
def still : CompiledExecQueueProgram.Oracle :=
  ⟨fun _ => [], fun _ => none, fun _ => none, fun _ => none⟩

/-- The nested route is never reached: no recovery event is drained. -/
def noRoute : CompiledCollectProgram.Oracle := ⟨fun _ _ => ⟨[], [], [], none, none⟩⟩

def c1 : Commit := ⟨⟨101, ⟨11, 1⟩⟩, ⟨201, 0⟩⟩
def c2 : Commit := ⟨⟨102, ⟨12, 2⟩⟩, ⟨202, 0⟩⟩

/-- Two jobs committed in order: after `collect`, `local` holds the notice of
the first job and then that of the second, at the positions of their
publications and of their acceptance by `commit`. -/
theorem twoJobs :
    ∃ k g, Run (start 0, {}) (k, g) ∧ Inv k g ∧
      g.enqueued = [c1, c2] ∧ g.completed = [(c1, 7), (c2, 8)] ∧
      k.localQueue = [appliedOf c1 7, appliedOf c2 8] ∧
      k.exec.commits = [] ∧ k.exec.applied = 2 ∧ k.exec.events = [] := by
  have r :=
    ((((((((Run.refl (start 0, ({} : Hist))).step (.commit (block := c1.block) (qc := c1.qc) rfl)).step
      (.commit (block := c2.block) (qc := c2.qc) rfl)).step
      (.other (some .commit) none [] [])).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 7)) rfl
        ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩)).step
      (.other (some .commit) none [] [])).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 8)) rfl
        ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩)).step
      (.collect (o := noRoute) rfl))
  exact ⟨_, _, r, r.inv (start_inv 0), rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- The positional theorem applied to the first run: the notice at position
`i` of `local` is that of publication `i`. -/
theorem twoJobs_positions :
    (applied [appliedOf c1 7, appliedOf c2 8])[0]? = some (appliedOf c1 7) ∧
      (applied [appliedOf c1 7, appliedOf c2 8])[1]? = some (appliedOf c2 8) := by
  decide

/-- A failed append (`Appended { durable: false }`) is quiet: the job stays at
the front and no notice is pushed. The retried append succeeds and the commit
stage publishes exactly one notice, for that job. -/
theorem retriedAppend :
    ∃ k g, Run (start 0, {}) (k, g) ∧ Inv k g ∧
      g.enqueued = [c1] ∧ g.completed = [(c1, 7)] ∧
      k.localQueue = [appliedOf c1 7] ∧ (applied k.localQueue).length = 1 ∧
      k.exec.commits = [] ∧ k.exec.applied = 1 := by
  have r :=
    (((((((((Run.refl (start 0, ({} : Hist))).step (.commit (block := c1.block) (qc := c1.qc) rfl)).step
      (.other (some .append) none [] [])).step
      (.quietDone (o := still) (now := 0) (d := .appended false) rfl ⟨rfl, rfl, [], rfl⟩)).step
      (.other (some .append) none [] [])).step
      (.quietDone (o := still) (now := 0) (d := .appended true) rfl ⟨rfl, rfl, [], rfl⟩)).step
      (.other (some .commit) none [] [])).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 7)) rfl
        ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩)).step
      (.collect (o := noRoute) rfl))
  exact ⟨_, _, r, r.inv (start_inv 0), rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- `FeedbackAgreement.Inputs` from a compiled run: one job with the concrete
provenance `Example.prov` is committed, published and collected; the queue is
the final `local`. -/
theorem oneJobInputs (b : DriverPersistence.Backoff) :
    ∃ k g, Run (start 0, {}) (k, g) ∧ k.localQueue = [appliedOf Example.job 7] ∧
      ∃ prov : (∀ p ∈ g.completed, Prov WitnessBase.history WitnessBase.domain p.1),
        FeedbackAgreement.Inputs (steps g prov b) ⟨false, k.localQueue.map CompiledCollect.enc⟩ [] := by
  have r :=
    ((((Run.refl (start 0, ({} : Hist))).step
      (.commit (block := Example.job.block) (qc := Example.job.qc) rfl)).step
      (.other (some .commit) none [] [])).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 7)) rfl
        ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩)).step
      (.collect (o := noRoute) rfl)
  refine ⟨_, _, r, rfl, fun p mem => ?_, inputsLocal (r.inv (start_inv 0)) _ b false [] (by simp)⟩
  have : p = (Example.job, 7) := by simpa using mem
  subst this
  exact Example.prov

/-- The failed append itself, on the compiled `done`: `commits` and the event
vector are unchanged. -/
theorem failedAppendQuiet :
    CompiledExecQueueProgram.done still
        { running := some .append, commits := [c1], applied := 0, halted := none, events := [] } 0
        (.appended false) =
      some ({ running := none, commits := [c1], applied := 0, halted := none, events := [] }, none) :=
  rfl

/-! ### Stage runs: compiled `commit_step` and `done` with the stage cursor

The same two runs over `NativeNoticeStages.SRun`: every stage operation is
issued by the compiled `commit_step` (behind the guard of `next`) and every
completion is the compiled stage `done`, so no `other` step sets `running`.
The scheduler prefix of each publication is the `CommitApply` replay of the
record the run derives (`NativeNoticeStages.published_trace`). -/

open NativeNoticeStages (SKernel SHist SRun Mark replay)

/-- The certificate result the stage program compares `Prepared` answers with. -/
def res0 : CompiledExecQueueProgram.Qc → Nat := fun _ => 5

theorem still_stageFree : CompiledCommitStage.StageFree still := fun _ => rfl

theorem noRoute_stageFree : NativeNoticeStages.RouteStageFree noRoute := fun _ _ => rfl

/-- The record of a job served without failures. -/
def cleanRecord (x : Commit) : List Mark :=
  [.issued (.prepare x), .prepared x 5, .issued (.append x), .durable x, .issued (.commit x)]

/-- Two jobs, each prepared, appended and published through the compiled
stage calls. The run derives one record per publication, and each record's
replay is a reachable `CommitApply` trace in `Appended` (the derived prefix). -/
theorem twoJobsStaged :
    ∃ k g, SRun res0 (SKernel.start 0, {}) (k, g) ∧
      g.base.completed = [(c1, 7), (c2, 8)] ∧ g.marks = [cleanRecord c1, cleanRecord c2] ∧
      k.localQueue = [appliedOf c1 7, appliedOf c2 8] ∧ k.exec.commits = [] ∧
      ∀ (b : DriverPersistence.Backoff) (h : CommitApply.Head), h.qc.fields.value.result = 5 →
        CommitApply.Trace b 0 h .appended (replay b h (cleanRecord c1)).cursor
            (replay b h (cleanRecord c1)).log ∧
          CommitApply.Trace b 0 h .appended (replay b h (cleanRecord c2)).cursor
            (replay b h (cleanRecord c2)).log := by
  have r :=
    ((((((((((((((((SRun.refl (res := res0) (SKernel.start 0, ({} : SHist))).step
      (.commit (block := c1.block) (qc := c1.qc) rfl)).step
      (.commit (block := c2.block) (qc := c2.qc) rfl)).step
      (.step rfl rfl rfl)).step
      (.preparedDone (o := still) (now := 0) (d := .prepared (.ok (some 5))) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.durableDone (o := still) (now := 0) (d := .appended true) still_stageFree rfl rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 7)) still_stageFree rfl
        ⟨⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.preparedDone (o := still) (now := 0) (d := .prepared (.ok (some 5))) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.durableDone (o := still) (now := 0) (d := .appended true) still_stageFree rfl rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 8)) still_stageFree rfl
        ⟨⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩, rfl, rfl, rfl, rfl⟩)).step
      (.collect (o := noRoute) noRoute_stageFree rfl))
  refine ⟨_, _, r, rfl, rfl, rfl, rfl, fun b h hres =>
    ⟨(NativeNoticeStages.published_trace (x := c1) (cfg := 7) (ms := cleanRecord c1) r ?_ b h hres).1,
      (NativeNoticeStages.published_trace (x := c2) (cfg := 8) (ms := cleanRecord c2) r ?_ b h hres).1⟩⟩
  · exact List.mem_cons_self
  · exact List.mem_cons_of_mem _ List.mem_cons_self

/-- The record of a job whose first append was not durable and whose first
publication was retried: the failed append is quiet (not recorded), the
retried publication resets the stage to `Fresh` with the append kept, and the
second preparation goes straight to `Commit`. -/
def retriedRecord (x : Commit) : List Mark :=
  [.issued (.prepare x), .prepared x 5, .issued (.append x), .issued (.append x), .durable x,
    .issued (.commit x), .retried x, .issued (.prepare x), .prepared x 5, .issued (.commit x)]

/-- The retried-append run on the compiled stage calls, followed by a retried
publication: exactly one notice, for that job; the derived record's replay is
a reachable `CommitApply` trace in `Appended`. -/
theorem retriedAppendStaged :
    ∃ k g, SRun res0 (SKernel.start 0, {}) (k, g) ∧
      g.base.completed = [(c1, 7)] ∧ g.marks = [retriedRecord c1] ∧
      k.localQueue = [appliedOf c1 7] ∧ k.exec.commits = [] ∧
      ∀ (b : DriverPersistence.Backoff) (h : CommitApply.Head), h.qc.fields.value.result = 5 →
        CommitApply.Trace b 0 h .appended (replay b h (retriedRecord c1)).cursor
          (replay b h (retriedRecord c1)).log := by
  have r :=
    (((((((((((((((SRun.refl (res := res0) (SKernel.start 0, ({} : SHist))).step
      (.commit (block := c1.block) (qc := c1.qc) rfl)).step
      (.step rfl rfl rfl)).step
      (.preparedDone (o := still) (now := 0) (d := .prepared (.ok (some 5))) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.quietDone (o := still) (now := 0) (d := .appended false) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, Or.inl rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.durableDone (o := still) (now := 0) (d := .appended true) still_stageFree rfl rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.retriedDone (o := still) (now := 0) (d := .committed (.error .retryable)) still_stageFree rfl rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, Or.inl rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.preparedDone (o := still) (now := 0) (d := .prepared (.ok (some 5))) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl)).step
      (.publish (o := still) (now := 0) (d := .committed (.ok 7)) still_stageFree rfl
        ⟨⟨rfl, rfl, rfl, rfl, rfl, ⟨[], [], rfl⟩, rfl⟩, rfl, rfl, rfl, rfl⟩)).step
      (.collect (o := noRoute) noRoute_stageFree rfl))
  refine ⟨_, _, r, rfl, rfl, rfl, rfl, fun b h hres =>
    (NativeNoticeStages.published_trace (x := c1) (cfg := 7) (ms := retriedRecord c1) r ?_ b h hres).1⟩
  exact List.mem_cons_self

/-- The stage invariant is satisfiable along a stage run: the conclusions of
`issue_order` at the state after the second `commit_step` of the
retried-append run (the `Append` of `c1` in flight). -/
theorem retriedAppend_issueOrder :
    ∃ k g, SRun res0 (SKernel.start 0, {}) (k, g) ∧ k.exec.running = some .append ∧
      g.front = [.issued (.prepare c1), .prepared c1 5, .issued (.append c1)] := by
  have r :=
    (((((SRun.refl (res := res0) (SKernel.start 0, ({} : SHist))).step
      (.commit (block := c1.block) (qc := c1.qc) rfl)).step
      (.step rfl rfl rfl)).step
      (.preparedDone (o := still) (now := 0) (d := .prepared (.ok (some 5))) still_stageFree rfl
        ⟨⟨rfl, rfl, [], rfl⟩, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)).step
      (.step rfl rfl rfl))
  exact ⟨_, _, r, rfl, rfl⟩

end Sumeragi.NativeNoticeOriginWitness
