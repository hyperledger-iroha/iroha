import Sumeragi.RouteInstall
import Sumeragi.DriverFeedback

/-! Application safety for arbitrary mixtures of certificate entry routes.
Each worker step carries its emitted job and reached cursor. Arrival batches
are built from that worker's actual output and other local events. The
correspondence of native queues, replies and authenticated schedules remains
the caller's interface. This direction makes no progress assumption. -/
namespace Sumeragi.RouteFeedback

open RouteInstall (Schedule)
open DriverFeedback (Item Turn)
open CommitApply (Mark)

structure Worker (a : Schedule) where
  state : CommitInstall.State
  installed : List VotePool.QC
  jobs : List CommitInstall.Applied
  run : RouteInstall.Run a state installed jobs
  job : CommitInstall.Applied
  emitted : job ∈ jobs
  clock : DriverPersistence.Backoff
  previous : UInt64
  phase : CommitApply.Phase
  cursor : CommitApply.Cursor
  log : List Mark
  trace : CommitApply.Trace clock previous (CertifiedApply.head job) phase cursor log
  input : CommitApply.Input

def Worker.completion (w : Worker a) :=
  CommitApply.run w.clock w.previous (CertifiedApply.head w.job) w.phase w.cursor w.input

inductive Arrival (a : Schedule) where
  | worker (step : Worker a)
  | other (value : Item) (outside : ∀ k hash header cfg, value ≠ .worker (.blockApplied k hash header cfg))

def Arrival.item : Arrival a → Option Item
  | .worker w => w.completion.event.map Item.worker
  | .other value _ => some value

structure Dispatch (a : Schedule) where
  halted : Bool
  initial : List (Arrival a)
  later : List (Turn × List (Arrival a))
  height : UInt64
  hash : Nat
  header : Nat
  config : Nat

def Dispatch.raw (v : Dispatch a) := CommitApply.Event.blockApplied v.height v.hash v.header v.config
def Dispatch.queue (v : Dispatch a) := DriverFeedback.collect ⟨v.halted,[]⟩ (v.initial.filterMap Arrival.item)
def Dispatch.turns (v : Dispatch a) :=
  v.later.map fun (t,batch) => {t with incoming := batch.filterMap Arrival.item}

def Dispatch.seen (v : Dispatch a) := DriverFeedback.Dispatch.notice v.raw ∈ DriverFeedback.run v.queue v.turns

structure Origin (v : Dispatch a) (w : Worker a) : Prop where
  source : Arrival.worker w ∈ v.initial ++ v.later.flatMap Prod.snd
  completion : w.completion.event = some v.raw
  height : v.height = w.job.qc.fields.height
  block : v.hash = w.job.qc.fields.value.blockHash
  header : v.header = w.job.body.headerId
  body : RouteInstall.BodyBound w.job
  domain : (a.domain v.height).matches w.job.qc.fields
  certified : HonestCommitQC (a.history v.height) w.job.qc.fields.view.toNat w.job.qc.fields.value
  durable : let head := CertifiedApply.head w.job
    [Mark.checked head,.durable head,.applied v.raw].Sublist (w.log ++ w.completion.edge.marks head)

theorem dispatched (v : Dispatch a) (hit : v.seen) : ∃ w, Origin v w := by
  have arrived := DriverFeedback.origin hit
  have member : Item.worker v.raw ∈ (v.initial ++ v.later.flatMap Prod.snd).filterMap Arrival.item := by
    rw [List.filterMap_append,List.mem_append]
    rcases arrived with initial | ⟨t,inturn,found⟩
    · rw [Dispatch.queue,DriverFeedback.collected] at initial
      exact Or.inl (List.mem_filter.mp initial).1
    · obtain ⟨⟨base,batch⟩,row,rfl⟩ := List.mem_map.mp inturn
      obtain ⟨x,inBatch,emits⟩ := List.mem_filterMap.mp found
      exact Or.inr (List.mem_filterMap.mpr ⟨x,List.mem_flatMap.mpr ⟨(base,batch),row,inBatch⟩,emits⟩)
  obtain ⟨x,source,raw⟩ := List.mem_filterMap.mp member
  cases x with
  | other item outside => exact False.elim (outside _ _ _ _ (Option.some.inj raw))
  | worker w =>
    have output : w.completion.event = some v.raw := by simpa [Arrival.item] using raw
    obtain ⟨_,height,hash,header,order⟩ := CommitApply.observedApplied w.trace output
    obtain ⟨domain,_,cert⟩ := w.run.emitted w.emitted
    have body := w.run.bodyBound w.emitted
    have same := height.trans body.1
    have sameEvent : v.raw = CommitApply.appliedEvent (CertifiedApply.head w.job) v.config := by
      unfold Dispatch.raw
      rw [height,hash,header]
      rfl
    exact ⟨w,source,output,same,hash,header,body,same.symm ▸ domain,same.symm ▸ cert,sameEvent.symm ▸ order⟩

/-- Both receiving reducers checked and published a header and config update.
The worker marks retain the checked execution result through publication. -/
structure Application (a : Schedule) extends Dispatch a where
  selected : toDispatch.seen
  decode : Nat → Option AppliedNotice.Update
  update : AppliedNotice.Update
  decoded : decode config = some update
  headers : AppliedNotice.Headers
  valid : AppliedNotice.Config → Bool
  state : AppliedNotice.State
  changes : List (UInt64 × AppliedNotice.Slot)
  accepted : AppliedNotice.consume headers valid state ⟨height,hash,header,update⟩ = some changes

def Application.after (v : Application a) :=
  AppliedNotice.publish v.state ⟨v.height,v.hash,v.header,v.update⟩ (some v.changes)

theorem Application.bound (v : Application a) :
    ∃ w, Origin v.toDispatch w ∧
      CertifiedApply.notice v.decode v.raw = some ⟨v.height,v.hash,v.header,v.update⟩ ∧
      v.after.applied = w.job.qc.fields.height ∧
      v.headers.hash w.job.body.headerId = w.job.qc.fields.value.blockHash := by
  obtain ⟨w,origin⟩ := dispatched v.toDispatch v.selected
  have hash := (AppliedNotice.accepted.mp v.accepted).2.2.1
  exact ⟨w,origin,by simp [CertifiedApply.notice,Dispatch.raw,v.decoded],origin.height,
    origin.header ▸ hash.trans origin.block⟩

theorem agreement (left right : Application a) (same : left.height = right.height)
    (rules : HonestMemberRules (a.history right.height)) :
    ∃ x y, Origin left.toDispatch x ∧ Origin right.toDispatch y ∧ left.hash = right.hash ∧
      x.job.qc.fields.value.result = y.job.qc.fields.value.result := by
  obtain ⟨x,first,_,_,_⟩ := left.bound
  obtain ⟨y,second,_,_,_⟩ := right.bound
  have cert := first.certified
  rw [same] at cert
  have value := honestAgreement rules cert second.certified
  exact ⟨x,y,first,second,by rw [first.block,second.block,value],congrArg Value.result value⟩

end Sumeragi.RouteFeedback
