import Sumeragi.CompiledCollect
import Sumeragi.FeedbackAgreement
import Sumeragi.WitnessBase

/-! Notice origin over compiled driver calls.

A run is a sequence of `Call`s on the modelled node state (`Kernel`: the
modelled `ExecSched` and the `local` queue). Four kinds are compiled from MIR:
`ExecSched::commit`, `ExecSched::done` (split by `CompiledExecQueue.done_cases`
into a quiet completion and a publication), `Kernel::collect` and the
`local.pop_front` of `Kernel::next_input` (`select`). Every other driver call is
an `other` step: it may set `running` and `halted` and add quiet events to the
event vector and to `local`, and it leaves `commits` and `applied` alone.

`Hist` records, for the proofs only, the jobs `commit` accepted, the
publications `done` made, every event appended to `local` and how many notices
`select` consumed. `Inv` holds from the compiled `ExecSched::new` and is kept by
every call. From it:

* `streamAt`: the `j`-th `BlockApplied` ever appended to `local` is the notice
  of the `j`-th publication, whose job is the `j`-th job `commit` accepted;
* `queueAt`: the `i`-th `BlockApplied` now in `local` is the notice of
  publication number `popped + i`;
* `inputs`, `inputsLocal`: `FeedbackAgreement.Inputs` for the steps built from
  the publications, given the provenance (`Prov`) of each published job.

Hypotheses that remain: see `Prov` (what a `FeedbackAgreement.Step` needs that
the driver does not determine; `Example.prov` is a concrete instance) and the
`other` constructor (driver calls not compiled here). The worker behind
`ExecDone` is an input: any completion value is allowed. -/
namespace Sumeragi.NativeNoticeOrigin

open CompiledExecQueueProgram (Sched Commit Quiet Done Body Qc Running)
open CompiledCollectProgram (Kernel)
open CompiledExecQueue (applied appliedOf Quietly Published)
open CompiledCollect (Ev enc isNotice)

/-- Proof-only record of a run. -/
structure Hist where
  enqueued : List Commit := []
  completed : List (Commit × Nat) := []
  appended : List Ev := []
  popped : Nat := 0

def noticeOf (p : Commit × Nat) : Ev := appliedOf p.1 p.2

/-- One driver call on the modelled state. -/
inductive Call : Kernel × Hist → Kernel × Hist → Prop where
  /-- Compiled `ExecSched::commit`. -/
  | commit {k : Kernel} {g : Hist} {block : Body} {qc : Qc} {s : Sched} :
      CompiledExecQueueProgram.commit k.exec block qc = some s →
      Call (k, g) ({k with exec := s},
        {g with enqueued := g.enqueued ++ if k.exec.halted.isSome then [] else [{ block, qc }]})
  /-- Compiled `ExecSched::done`, a quiet completion. -/
  | quietDone {k : Kernel} {g : Hist} {o now d s r} :
      CompiledExecQueueProgram.done o k.exec now d = some (s, r) → Quietly k.exec s →
      Call (k, g) ({k with exec := s}, g)
  /-- Compiled `ExecSched::done`, a publication of the front job. -/
  | publish {k : Kernel} {g : Hist} {o now d s r x cfg} :
      CompiledExecQueueProgram.done o k.exec now d = some (s, r) → Published k.exec d s r x cfg →
      Call (k, g) ({k with exec := s}, {g with completed := g.completed ++ [(x, cfg)]})
  /-- Compiled `Kernel::collect`. -/
  | collect {k : Kernel} {g : Hist} {o k'} :
      CompiledCollectProgram.collect o k = some k' →
      Call (k, g) (k', {g with
        enqueued := g.enqueued ++ k'.exec.commits.drop k.exec.commits.length
        appended := g.appended ++ k'.localQueue.drop k.localQueue.length})
  /-- `Kernel::next_input` taking the front of `local`. -/
  | select {k : Kernel} {g : Hist} {x rest} :
      k.localQueue = x :: rest →
      Call (k, g) ({k with localQueue := rest},
        {g with popped := g.popped + if CompiledExecQueue.Event.isApplied x then 1 else 0})
  /-- Any other driver call (hypothesis): quiet events only, `commits` and
  `applied` untouched. -/
  | other {k : Kernel} {g : Hist} (running : Option Running) (halted : Option Nat)
      (events answers : List Quiet) :
      Call (k, g)
        ({ exec :=
            { k.exec with
              running := running
              halted := halted
              events := k.exec.events ++ events.map Quiet.event }
           localQueue := k.localQueue ++ answers.map Quiet.event },
         { g with appended := g.appended ++ answers.map Quiet.event })

/-- Every normal return of the compiled `done` is a `Call`. -/
theorem done_call {k : Kernel} (g : Hist) {o now d s r}
    (h : CompiledExecQueueProgram.done o k.exec now d = some (s, r)) :
    Call (k, g) ({k with exec := s}, g) ∨
      ∃ x cfg, Call (k, g) ({k with exec := s}, {g with completed := g.completed ++ [(x, cfg)]}) := by
  rcases CompiledExecQueue.done_cases h with q | ⟨x, cfg, p⟩
  · exact Or.inl (.quietDone h q)
  · exact Or.inr ⟨x, cfg, .publish h p⟩

inductive Run : Kernel × Hist → Kernel × Hist → Prop where
  | refl (a) : Run a a
  | step {a b c} : Run a b → Call b c → Run a c

structure Inv (k : Kernel) (g : Hist) : Prop where
  fifo : g.completed.map Prod.fst ++ k.exec.commits = g.enqueued
  emitted : applied g.appended ++ applied k.exec.events = g.completed.map noticeOf
  queued : applied k.localQueue = (applied g.appended).drop g.popped
  popped : g.popped ≤ (applied g.appended).length

/-- The initial node: compiled `ExecSched::new` and an empty `local`
(`Kernel` is built in `Kernel::start` with `VecDeque::new()`). -/
def start (appliedHeight : UInt64) : Kernel := ⟨CompiledExecQueueProgram.new appliedHeight, []⟩

theorem start_inv (a : UInt64) : Inv (start a) {} := by
  obtain ⟨ev, cm, _⟩ := CompiledExecQueue.new_empty a
  refine ⟨?_, ?_, ?_, ?_⟩ <;> simp [start, ev, cm]

/-- What a restarted node needs before its first compiled call: no event in
the vector, no commit job and nothing in `local` that the ghost record does not
account for. A node that rebuilds its kernel with `Kernel::start` (hence
`ExecSched::new`) has it; a node that kept `local` or the event vector across
a restart does not. -/
def Restarted (k : Kernel) : Prop := k.exec.events = [] ∧ k.exec.commits = [] ∧ k.localQueue = []

theorem restarted_inv {k : Kernel} (r : Restarted k) : Inv k {} := by
  obtain ⟨ev, cm, lq⟩ := r
  refine ⟨?_, ?_, ?_, ?_⟩ <;> simp [ev, cm, lq]

private theorem drop_cons_succ {α} {l t : List α} {n : Nat} {x : α} (h : l.drop n = x :: t) :
    l.drop (n + 1) = t := by
  rw [← List.drop_drop, h]
  rfl

private theorem drop_append_le {α} {a b : List α} {n : Nat} (h : n ≤ a.length) :
    (a ++ b).drop n = a.drop n ++ b := List.drop_append_of_le_length h

theorem Call.inv {a b : Kernel × Hist} (c : Call a b) (inv : Inv a.1 a.2) : Inv b.1 b.2 := by
  cases c with
  | @commit k g block qc s hc =>
    rw [CompiledExecQueue.commit_eq, Option.some.injEq] at hc
    subst hc
    obtain ⟨f, e, q, p⟩ := inv
    dsimp only at f e q p
    cases hh : k.exec.halted.isSome <;> simp only [ite_true, ite_false, Bool.false_eq_true]
    · exact ⟨by rw [← f, List.append_assoc], e, q, p⟩
    · exact ⟨by simpa using f, e, q, p⟩
  | @quietDone k g o now d s r _ q =>
    obtain ⟨f, e, qd, p⟩ := inv
    dsimp only at f e qd p
    exact ⟨by rw [q.1]; exact f, by rw [q.applied]; exact e, qd, p⟩
  | @publish k g o now d s r x cfg _ p =>
    obtain ⟨f, e, qd, pp⟩ := inv
    dsimp only at f e qd pp
    refine ⟨?_, ?_, qd, pp⟩
    · cases hc : k.exec.commits with
      | nil => have := p.front; rw [hc] at this; contradiction
      | cons y ys =>
        have fr := p.front
        rw [hc] at fr
        cases fr
        simp only [p.popped, hc, List.tail_cons, List.map_append, List.map_cons, List.map_nil,
          List.append_assoc, List.cons_append, List.nil_append]
        rw [← f, hc]
    · simp only [p.applied, List.map_append, List.map_cons, List.map_nil, ← e, List.append_assoc]
      rfl
  | @collect k g o k' hc =>
    obtain ⟨f, e, qd, p⟩ := inv
    dsimp only at f e qd p
    obtain ⟨notices, quiet, _, ⟨more, cm⟩, ⟨added, lq⟩⟩ := CompiledCollect.collect_moved hc
    have dropC : k'.exec.commits.drop k.exec.commits.length = more := by simp [cm]
    have dropL : k'.localQueue.drop k.localQueue.length = added := by simp [lq]
    simp only [dropC, dropL]
    have addedN : applied added = applied k.exec.events := by
      rw [lq, CompiledExecQueue.applied_append] at notices
      exact List.append_cancel_left notices
    refine ⟨by rw [cm, ← f, List.append_assoc], ?_, ?_, ?_⟩
    · simp only [CompiledExecQueue.applied_append, quiet, List.append_nil, addedN, e]
    · simp only [lq, CompiledExecQueue.applied_append, qd, addedN]
      exact (drop_append_le p).symm
    · simp only [CompiledExecQueue.applied_append, List.length_append]
      omega
  | @select k g x rest hl =>
    obtain ⟨f, e, qd, p⟩ := inv
    dsimp only at f e qd p
    rw [hl] at qd
    refine ⟨f, e, ?_, ?_⟩ <;> cases hx : CompiledExecQueue.Event.isApplied x <;>
      simp only [ite_true, ite_false, Bool.false_eq_true, Nat.add_zero]
    · simpa [applied, hx] using qd
    · have : applied (x :: rest) = x :: applied rest := by simp [applied, hx]
      rw [this] at qd
      exact (drop_cons_succ qd.symm).symm
    · exact p
    · have : applied (x :: rest) = x :: applied rest := by simp [applied, hx]
      rw [this] at qd
      have len := congrArg List.length qd
      simp only [List.length_cons, List.length_drop] at len
      omega
  | @other k g running halted events answers =>
    obtain ⟨f, e, qd, p⟩ := inv
    dsimp only at f e qd p
    refine ⟨f, ?_, ?_, ?_⟩ <;>
      simp only [CompiledExecQueue.applied_append, CompiledExecQueue.applied_quiet, List.append_nil]
    · exact e
    · exact qd
    · exact p

theorem Run.inv {a b : Kernel × Hist} (r : Run a b) (inv : Inv a.1 a.2) : Inv b.1 b.2 := by
  induction r with
  | refl => exact inv
  | step _ c ih => exact c.inv ih

private theorem prefix_get {α} {a b : List α} {j : Nat} {y : α} (h : a[j]? = some y) :
    (a ++ b)[j]? = some y := by
  rw [List.getElem?_append_left (List.getElem?_eq_some_iff.mp h).1]
  exact h

/-- The `j`-th notice ever appended to `local` is the notice of the `j`-th
publication, whose job is the `j`-th job accepted by `commit`. -/
theorem streamAt {k : Kernel} {g : Hist} (inv : Inv k g) {j : Nat} {e : Ev}
    (hit : (applied g.appended)[j]? = some e) :
    ∃ x cfg, g.completed[j]? = some (x, cfg) ∧ g.enqueued[j]? = some x ∧ e = appliedOf x cfg := by
  have h1 : (g.completed.map noticeOf)[j]? = some e := by
    rw [← inv.emitted]
    exact prefix_get hit
  rw [List.getElem?_map] at h1
  cases hc : g.completed[j]? with
  | none => rw [hc] at h1; contradiction
  | some p =>
    rw [hc] at h1
    obtain ⟨x, cfg⟩ := p
    refine ⟨x, cfg, rfl, ?_, (Option.some.inj h1).symm⟩
    rw [← inv.fifo]
    have hm : (g.completed.map Prod.fst)[j]? = some x := by rw [List.getElem?_map, hc]; rfl
    exact prefix_get hm

/-- The `i`-th notice now waiting in `local` is the notice of publication
number `popped + i`. -/
theorem queueAt {k : Kernel} {g : Hist} (inv : Inv k g) {i : Nat} {e : Ev}
    (hit : (applied k.localQueue)[i]? = some e) :
    ∃ x cfg, g.completed[g.popped + i]? = some (x, cfg) ∧ g.enqueued[g.popped + i]? = some x ∧
      e = appliedOf x cfg := by
  rw [inv.queued, List.getElem?_drop] at hit
  exact streamAt inv hit

/-- A notice taken by `select` is the notice of publication number `popped`. -/
theorem selectedAt {k : Kernel} {g : Hist} (inv : Inv k g) {x : Ev} {rest : List Ev}
    (front : k.localQueue = x :: rest) (notice : CompiledExecQueue.Event.isApplied x = true) :
    ∃ y cfg, g.completed[g.popped]? = some (y, cfg) ∧ g.enqueued[g.popped]? = some y ∧
      x = appliedOf y cfg := by
  have : (applied k.localQueue)[0]? = some x := by simp [front, applied, notice]
  simpa using queueAt inv this

/-! ### `FeedbackAgreement.Inputs` from the compiled run -/

open CertifiedApply (head)

variable {c : Committee} {H : History c} {d : VotePoolAgreement.Domain}

/-- Provenance of one published job (hypothesis, per job). The driver does not
determine these fields: the formation and installation of the certificate, and
the available item `CommitBlock` was built from. The three equations say that
the compiled job carries that item's height, header and certified block hash. -/
structure Prov (H : History c) (d : VotePoolAgreement.Domain) (x : Commit) where
  formation : VoteOrigin.Formation H d
  site : CertifiedApply.Site formation
  available : CertifiedApply.Available site
  height : (head available.item).height = x.block.header.height
  header : (head available.item).header = x.block.header.id
  hash : (head available.item).qc.fields.value.blockHash = x.qc.blockHash

/-- A reachable scheduler cursor for one head, ready to publish: the worker
acknowledged a matching preparation and the durable append, and the publish
operation is in flight. -/
theorem publishReady (b : DriverPersistence.Backoff) (previous : UInt64) (j : CommitApply.Head)
    (tail : List CommitApply.Head) :
    CommitApply.Trace b previous j .appended {tail, busy := true} [.checked j, .durable j] := by
  have p2 := CommitApply.preparedWorkerTrace b previous j tail _ rfl
  exact ((p2.step (.poll 0 (fun _ => false) true)).step (.done 0 (.appended true none))).step
    (.poll 0 (fun _ => false) true)

/-- The `FeedbackAgreement.Step` of a published job: the publish completion
with the configuration the compiled `done` received. Its scheduler prefix is a
reachable `CommitApply` trace for the same head (`publishReady`); it is not
derived from the compiled stage sequence. -/
def Prov.step {x : Commit} (p : Prov H d x) (b : DriverPersistence.Backoff) (cfg : Nat) :
    FeedbackAgreement.Step H d where
  formation := p.formation
  site := p.site
  available := p.available
  backoff := b
  previous := 0
  phase := .appended
  cursor := {busy := true}
  log := [.checked (head p.available.item), .durable (head p.available.item)]
  prior := publishReady b 0 _ []
  input := .done 0 (.published cfg)

theorem Prov.step_event {x : Commit} (p : Prov H d x) (b : DriverPersistence.Backoff) (cfg : Nat) :
    (p.step b cfg).result.event = some (CommitApply.appliedEvent (head p.available.item) cfg) := by
  simp [Prov.step, FeedbackAgreement.Step.result, FeedbackAgreement.Step.job, CommitApply.run,
    CommitApply.complete]

theorem Prov.enc {x : Commit} (p : Prov H d x) (cfg : Nat) :
    enc (appliedOf x cfg) = .worker (CommitApply.appliedEvent (head p.available.item) cfg) := by
  simp only [CompiledCollect.enc, appliedOf, CommitApply.appliedEvent, p.height, p.header, p.hash]

/-- The steps of a run: one per publication. -/
def steps (g : Hist) (prov : ∀ p ∈ g.completed, Prov H d p.1) (b : DriverPersistence.Backoff) :
    List (FeedbackAgreement.Step H d) :=
  g.completed.attach.map fun ⟨p, mem⟩ => (prov p mem).step b p.2

private theorem enc_notice {y : Ev} {e : CommitApply.Event} (h : enc y = .worker e)
    (applied : ∃ hgt hash hdr cfg, e = .blockApplied hgt hash hdr cfg) :
    CompiledExecQueue.Event.isApplied y = true := by
  obtain ⟨hgt, hash, hdr, cfg, rfl⟩ := applied
  cases y <;> simp_all [enc, CompiledExecQueue.Event.isApplied]

/-- `FeedbackAgreement.Inputs` for the steps of a run, for any queue and turns
whose notices were appended to `local` during the run. -/
theorem inputs {k : Kernel} {g : Hist} (inv : Inv k g) (prov : ∀ p ∈ g.completed, Prov H d p.1)
    (b : DriverPersistence.Backoff) (q : DriverFeedback.Queue) (turns : List DriverFeedback.Turn)
    (sources : ∀ e : CommitApply.Event,
      (DriverFeedback.Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, DriverFeedback.Item.worker e ∈ t.incoming) →
      (∃ hgt hash hdr cfg, e = .blockApplied hgt hash hdr cfg) →
      DriverFeedback.Item.worker e ∈ g.appended.map enc) :
    FeedbackAgreement.Inputs (steps g prov b) q turns := by
  intro hash header cfg e src
  obtain ⟨y, hy, ey⟩ := List.mem_map.mp (sources _ src ⟨_, _, _, _, rfl⟩)
  have notice := enc_notice ey ⟨_, _, _, _, rfl⟩
  have ya : y ∈ applied g.appended := List.mem_filter.mpr ⟨hy, notice⟩
  obtain ⟨j, hj, hjy⟩ := List.getElem_of_mem ya
  obtain ⟨x, cfg', hc, _, rfl⟩ := streamAt inv (List.getElem?_eq_some_iff.mpr ⟨hj, hjy⟩)
  have mem : (x, cfg') ∈ g.completed := List.mem_of_getElem? hc
  refine ⟨(prov _ mem).step b cfg', List.mem_map.mpr ⟨⟨_, mem⟩, List.mem_attach _ _, rfl⟩, ?_⟩
  rw [Prov.step_event]
  have := (prov _ mem).enc cfg'
  rw [ey] at this
  exact congrArg some (DriverFeedback.Item.worker.inj this).symm

/-- The queue observed at the end of a run is `local`; later turns may carry
any notice appended during the run. -/
theorem inputsLocal {k : Kernel} {g : Hist} (inv : Inv k g) (prov : ∀ p ∈ g.completed, Prov H d p.1)
    (b : DriverPersistence.Backoff) (halted : Bool) (turns : List DriverFeedback.Turn)
    (later : ∀ t ∈ turns, ∀ i ∈ t.incoming, isNotice i = true → i ∈ g.appended.map enc) :
    FeedbackAgreement.Inputs (steps g prov b) ⟨halted, k.localQueue.map enc⟩ turns := by
  refine inputs inv prov b _ turns fun e src ba => ?_
  obtain ⟨hgt, hash, hdr, cfg, rfl⟩ := ba
  rcases src with here | ⟨t, ht, hi⟩
  · obtain ⟨y, hy, ey⟩ := List.mem_map.mp here
    have notice := enc_notice ey ⟨_, _, _, _, rfl⟩
    have ya : y ∈ applied k.localQueue := List.mem_filter.mpr ⟨hy, notice⟩
    rw [inv.queued] at ya
    have yb : y ∈ applied g.appended := List.mem_of_mem_drop ya
    exact List.mem_map.mpr ⟨y, (List.mem_filter.mp yb).1, ey⟩
  · exact later t ht _ hi rfl

/-- Provenance per accepted job gives provenance per publication. -/
def provOfEnqueued {k : Kernel} {g : Hist} (inv : Inv k g) (prov : ∀ x ∈ g.enqueued, Prov H d x) :
    ∀ p ∈ g.completed, Prov H d p.1 := fun p mem =>
  prov p.1 (by rw [← inv.fifo]; exact List.mem_append_left _ (List.mem_map_of_mem mem))

/-! ### A concrete provenance

`Prov` holds together: the view-zero formation, installation site and
available body of `WitnessBase` give the provenance of the job that carries
that body's height and header and the certificate's block hash. -/
namespace Example

/-- The compiled job for `WitnessBase.avail0`. -/
noncomputable def job : Commit :=
  ⟨⟨0, ⟨(head WitnessBase.avail0.item).header, (head WitnessBase.avail0.item).height⟩⟩,
    ⟨(head WitnessBase.avail0.item).qc.fields.value.blockHash, 0⟩⟩

noncomputable def prov : Prov WitnessBase.history WitnessBase.domain job :=
  ⟨WitnessBase.formation0, WitnessBase.site0, WitnessBase.avail0, rfl, rfl, rfl⟩

end Example

end Sumeragi.NativeNoticeOrigin
