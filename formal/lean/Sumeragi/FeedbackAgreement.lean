import Sumeragi.DriverFeedback
import Sumeragi.AppliedWindow

/-! Safety of the return path for locally formed certificates. At the height
being compared, local BlockApplied inputs must come from the node's recorded
scheduler steps. This is an explicit interface assumption, including events
already in the queue. Other heights, unsuccessful callbacks, timers and
interleavings need no fairness or progress condition. Durability here means
the worker acknowledged the append for the original head. -/
namespace Sumeragi.FeedbackAgreement

open CertifiedApply (Site Available head notice)
open DriverFeedback (Queue Turn Item)
open CommitApply (Mark appliedEvent)
open VotePoolAgreement (Domain)

variable {c : Committee} {h : History c} {d : Domain}

/-- One actual input at a reachable scheduler cursor. Nothing requires it
to be a successful reply or even to emit an event. The body can also be the
resumed available item of DelayedApply.Late. -/
structure Step (h : History c) (d : Domain) where
  formation : VoteAuthentication.Formation h d
  site : Site formation
  available : Available site
  backoff : DriverPersistence.Backoff
  previous : UInt64
  phase : CommitApply.Phase
  cursor : CommitApply.Cursor
  log : List Mark
  prior : CommitApply.Trace backoff previous (head available.item) phase cursor log
  input : CommitApply.Input

def Step.job (w : Step h d) := head w.available.item
def Step.result (w : Step h d) :=
  CommitApply.run w.backoff w.previous w.job w.phase w.cursor w.input
def Step.marks (w : Step h d) := w.log ++ w.result.edge.marks w.job

/-- Provenance is checked on inputs, independently of the dispatch sequence
and of Core's acceptance. The records can include other failed attempts.
Repeated equal notices need no unique inverse from event to job. -/
def Inputs (steps : List (Step h d)) (q : Queue) (turns : List Turn) : Prop :=
  ∀ hash header cfg,
    let e := CommitApply.Event.blockApplied d.height hash header cfg
    (Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, Item.worker e ∈ t.incoming) →
      ∃ w ∈ steps, w.result.event = some e

/-- Construct mixed batches directly from worker steps. An opaque local input
may describe any other event or a callback at a different height. -/
inductive Source (h : History c) (d : Domain) where
  | worker (step : Step h d)
  | other (item : Item) (outside : ∀ hash header cfg,
      item ≠ .worker (.blockApplied d.height hash header cfg))

def Source.item : Source h d → Option Item
  | .worker w => w.result.event.map Item.worker
  | .other e _ => some e

def Source.record : Source h d → Option (Step h d)
  | .worker w => some w
  | .other .. => none

/-- Keep the actual worker records, including steps that emitted nothing.
Each input batch is drained before its corresponding selection. -/
def records (initial : List (Source h d)) (later : List (Turn × List (Source h d))) :=
  (initial ++ later.flatMap Prod.snd).filterMap Source.record

def turns (later : List (Turn × List (Source h d))) :=
  later.map fun (t,batch) => {t with incoming := batch.filterMap Source.item}

theorem fromBatches (halted : Bool) (initial : List (Source h d))
    (later : List (Turn × List (Source h d))) :
    Inputs (records initial later)
      (DriverFeedback.collect ⟨halted,[]⟩ (initial.filterMap Source.item)) (turns later) := by
  intro hash header cfg e source
  have mem : Item.worker e ∈ (initial ++ later.flatMap Prod.snd).filterMap Source.item := by
    rw [List.filterMap_append,List.mem_append]
    rcases source with queued | ⟨t,seen,arrived⟩
    · rw [DriverFeedback.collected] at queued
      exact Or.inl (List.mem_filter.mp queued).1
    · obtain ⟨⟨u,batch⟩,present,rfl⟩ := List.mem_map.mp seen
      obtain ⟨x,inBatch,output⟩ := List.mem_filterMap.mp arrived
      exact Or.inr (List.mem_filterMap.mpr ⟨x,List.mem_flatMap.mpr ⟨(u,batch),present,inBatch⟩,output⟩)
  obtain ⟨x,inLog,output⟩ := List.mem_filterMap.mp mem
  cases x with
  | worker w =>
    exact ⟨w,List.mem_filterMap.mpr ⟨.worker w,inLog,rfl⟩,by simpa [Source.item] using output⟩
  | other item outside =>
    exact False.elim (outside hash header cfg (Option.some.inj output))

structure Seen (h : History c) (d : Domain) where
  steps : List (Step h d)
  queue : Queue
  turns : List Turn
  inputs : Inputs steps queue turns
  raw : CommitApply.Event
  decode : Nat → Option AppliedNotice.Update
  event : AppliedNotice.Event
  selected : DriverFeedback.Dispatch.notice raw ∈ DriverFeedback.run queue turns
  decoded : notice decode raw = some event
  height : event.height = d.height

/-- Includes the actual raw event as the last mark of the ordered subsequence.
The job retains its body and full certificate even though the notification
itself carries only the block digest, height, header and configuration. -/
structure Bound (a : Seen h d) (w : Step h d) : Prop where
  recorded : w ∈ a.steps
  emitted : w.result.event = some a.raw
  installed : w.site.installed.tip.commitQC = some w.formation.qc
  offered : w.site.installed.result.emitted[w.available.older.length]? = some w.available.item
  domain : d.matches w.job.qc.fields
  certified : Certified h (.commit w.job.qc.fields.view.toNat w.job.qc.fields.value)
  authenticated : w.available.authenticated w.available.body
  parent : w.available.body.parent = w.site.state.tip.value
  height : a.event.height = w.job.height
  hash : a.event.blockHash = w.job.qc.fields.value.blockHash
  bodyHash : a.event.blockHash = w.available.body.hash
  header : a.event.header = w.job.header
  ordered : [Mark.checked w.job,.durable w.job,.applied a.raw].Sublist w.marks
  published : ∃ cfg, a.raw = appliedEvent w.job cfg ∧ a.decode cfg = some a.event.config ∧
    CommitApply.Trace w.backoff w.previous w.job (.applied cfg) w.result.cursor w.marks

private theorem decoded {decode raw e} (ok : notice decode raw = some e) :
    ∃ cfg, raw = .blockApplied e.height e.blockHash e.header cfg ∧ decode cfg = some e.config := by
  cases raw with
  | recovery | diverged => contradiction
  | blockApplied height hash header cfg =>
    cases found : decode cfg with
    | none => simp [notice,found] at ok
    | some update =>
      simp only [notice,found,Option.map_some,Option.some.injEq] at ok
      subst e
      exact ⟨cfg,rfl,found⟩

/-- Even an event later rejected by Core carries the identity and order of
its original job. This direction does not assume a successful schedule. -/
theorem dispatched (a : Seen h d) : ∃ w, Bound a w := by
  obtain ⟨cfg,raw,config⟩ := decoded a.decoded
  have source := DriverFeedback.origin a.selected
  rw [raw,a.height] at source
  obtain ⟨w,mem,out⟩ := a.inputs _ _ _ source
  rw [← a.height] at out
  obtain ⟨phase,height,hash,header,order⟩ :=
    CommitApply.observedApplied w.prior (i := w.input) out
  have same : a.raw = appliedEvent w.job cfg := by
    rw [raw,height,hash,header]
    rfl
  obtain ⟨offered,bodyHash,_,parent,auth⟩ := w.available.output
  obtain ⟨fields,domain,_⟩ := w.formation.certified
  rw [← fields] at domain
  have trace : CommitApply.Trace w.backoff w.previous w.job w.result.phase w.result.cursor w.marks :=
    w.prior.step w.input
  change w.result.phase = .applied cfg at phase
  rw [phase] at trace
  exact ⟨w,mem,raw.symm ▸ out,w.site.installation.2.2.1,offered,domain,
    w.site.installation.2.2.2,auth,parent,height,hash,hash.trans bodyHash.symm,header,
    same.symm ▸ order,⟨cfg,same,config,trace⟩⟩

structure Application (h : History c) (d : Domain) extends Seen h d where
  headers : AppliedNotice.Headers
  valid : AppliedNotice.Config → Bool
  state : AppliedNotice.State
  changes : List (UInt64 × AppliedNotice.Slot)
  consumed : AppliedNotice.consume headers valid state event = some changes

def Application.after (a : Application h d) :=
  AppliedNotice.publish a.state a.event (AppliedNotice.consume a.headers a.valid a.state a.event)

/-- Acceptance ties the checked header hash to the certified value and
publishes exactly the validated writes at the next watermark. -/
structure Applied (a : Application h d) (w : Step h d) : Prop extends Bound a.toSeen w where
  headerHeight : a.headers.height w.job.header = d.height
  headerHash : a.headers.hash w.job.header = w.job.qc.fields.value.blockHash
  committed : AppliedNotice.committed a.state.tip a.event = true
  next : a.after.applied.toNat = a.state.applied.toNat + 1
  watermark : a.after.applied = d.height
  plan : AppliedWindow.Plan a.valid a.state.slots a.event.height
    (a.headers.epoch a.event.header) a.event.config
  writes : a.changes = AppliedWindow.writes a.event.height a.event.config
  slots : a.after.slots = AppliedNotice.install a.state.tip.height a.state.slots a.changes

theorem accepted (a : Application h d) : ∃ w, Applied a w := by
  obtain ⟨w,b⟩ := dispatched a.toSeen
  obtain ⟨_,height,hash,commit,updates⟩ := AppliedNotice.accepted.mp a.consumed
  obtain ⟨next,slots⟩ := AppliedNotice.advanced a.consumed
  rw [height] at updates
  obtain ⟨plan,writes⟩ := AppliedWindow.updates_iff.mp updates
  refine ⟨w,b,?_,?_,commit,next,?_,plan,writes,slots⟩
  · rw [← b.header,height,a.height]
  · rw [← b.header,hash,b.hash]
  · rw [Application.after,a.consumed]
    exact a.height

/-- Equality holds for every pair of supporting jobs, even when an event
has multiple possible origins. This is agreement on both certified digests.
It makes no identification of configuration objects or signature sets. -/
theorem sameValue (rules : HonestRules h) {a b : Seen h d} {x y : Step h d}
    (left : Bound a x) (right : Bound b y) :
    a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  have eq : x.job.qc.fields.value = y.job.qc.fields.value :=
    VoteAuthentication.commitAgreement rules x.formation y.formation x.site.kind y.site.kind
  exact ⟨by rw [left.hash,right.hash,eq],eq⟩

theorem agreement (rules : HonestRules h) (a b : Application h d) :
    ∃ x y, Applied a x ∧ Applied b y ∧ a.event.blockHash = b.event.blockHash ∧
      x.job.qc.fields.value.result = y.job.qc.fields.value.result := by
  obtain ⟨x,left⟩ := accepted a
  obtain ⟨y,right⟩ := accepted b
  obtain ⟨hash,value⟩ := sameValue rules left.toBound right.toBound
  exact ⟨x,y,left,right,hash,congrArg Value.result value⟩

end Sumeragi.FeedbackAgreement
