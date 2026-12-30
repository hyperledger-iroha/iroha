import Sumeragi.CompiledValidateHeightProgram
import Sumeragi.DelayedApply
import Sumeragi.DriverFeedback
import Sumeragi.HeightResume
import Sumeragi.WorkerEmission

/-! Composition at a locally formed global CommitQC. The outstanding QC list
counts all stages from missing body to queued feedback. The concrete worker
queue may contain only part of it. Earlier service, the correspondence of
the projections to one execution, and successful environment observations
remain premises. In particular no fairness claim follows from a finite trace. -/
namespace Sumeragi.NodeApplication

open CertifiedApply AppliedNotice AppliedWindow TipWindow NativeApply
open CommitApply (Head appliedEvent)

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {s : Site f}

/-- Start before restart recommit. Install this QC at a configured consecutive
height, then process as many older notices as were outstanding at installation.
The intervening run may install children, prune slots and rotate epochs. -/
structure Cut (old : CommitInstall.Tip) (qc : VotePool.QC) (exec : Option CommitInstall.Execution) where
  tip : Tip
  slots : Window
  keys : List UInt64
  count : Nat
  domain : ∀ i slot, slots i = some slot → i ∈ keys
  checked : rangeOK tip.height keys count = true
  prior : State
  older : List VotePool.QC
  acceptedBefore : Nat
  past : Run ⟨tip.height,tip,slots⟩ [] prior older acceptedBefore
  cfg : Config
  same : noticeTip old = prior.tip
  consecutive : old.height.toNat + 1 = qc.fields.height.toNat
  ready : prior.slots qc.fields.height = some (.ready cfg)
  live : State
  outstanding : List VotePool.QC
  intervening : Run (afterCommit prior old qc exec) (older ++ [qc]) live outstanding older.length

abbrev AtSite (s : Site f) :=
  Cut s.state.tip f.qc (s.env.exec f.qc.fields.value.blockHash)

/-- The published header and decoded output at the receiving Core. Plan
checks primitive epoch, slot, validity and arithmetic conditions. -/
structure Projection (a : Available s) (config : Nat) (live : State) where
  decode : Nat → Option Update
  update : Update
  decoded : decode config = some update
  headers : Headers
  height : headers.height a.body.headerId = a.body.height
  hash : headers.hash a.body.headerId = a.body.hash
  plan : Plan CompiledValidateHeight.valid live.slots a.body.height (headers.epoch a.body.headerId) update

abbrev boot (p : AtSite s) : State := ⟨p.tip.height,p.tip,p.slots⟩

def event (a : Available s) (p : AtSite s) {config} (v : Projection a config p.live) :
    AppliedNotice.Event := ⟨a.body.height,f.qc.fields.value.blockHash,a.body.headerId,v.update⟩

def updated (a : Available s) (p : AtSite s) {config} (v : Projection a config p.live) : State :=
  publish p.live (event a p v) (some (writes a.body.height v.update))

/-- The worker notice advances exactly one position and leaves a valid prefix
for the next application. The induction supplies both live-tip tests. -/
theorem accept (a : Available s) (p : AtSite s) {config} (v : Projection a config p.live) :
    p.older.length ≤ 1 ∧
    notice v.decode (appliedEvent (head a.item) config) = some (event a p v) ∧
    consume v.headers CompiledValidateHeight.valid p.live (event a p v) = some (writes a.body.height v.update) ∧
    (∃ tail, p.outstanding = f.qc :: tail ∧
      Run (boot p) [] (updated a p v) tail (p.acceptedBefore + p.older.length + 1)) ∧
    Bounded (updated a p v) ∧
    consume v.headers CompiledValidateHeight.valid (updated a p v) (event a p v) = none := by
  have b := checkedInitial p.domain p.checked
  obtain ⟨small,step,anchor,⟨tail,eq⟩,past⟩ :=
    p.past.headAfter rfl b _ _ p.cfg p.same s.kind p.consecutive p.ready rfl p.intervening
  have height := a.output.2.2.1
  have n := (delivery a config v.decode v.update v.decoded v.headers v.height v.hash CompiledValidateHeight.valid
    p.live anchor (height.symm ▸ step) v.plan).consumed
  have ok : consume v.headers CompiledValidateHeight.valid p.live (event a p v) = some (writes a.body.height v.update) := n.2.1
  rw [eq] at past
  have next := past.applyNotice _ _ _ _ height rfl ok
  have again := duplicate ok
  rw [ok] at again
  exact ⟨small,n.1,ok,⟨tail,eq,next⟩,next.bounded b,again⟩

/-- Service of the prefix is a trace obligation. It permits retries and
requires the actual remaining queue on every publication. -/
inductive Drains (b : DriverPersistence.Backoff) (suffix : List Head) :
    UInt64 → List Head → UInt64 → Prop where
  | empty (previous) : Drains b suffix previous suffix previous
  | step {previous job rest final config log}
      (done : CommitApply.Trace b previous job (.applied config) {tail := rest} log)
      (more : Drains b suffix job.height rest final) :
      Drains b suffix previous (job :: rest) final

structure WorkInputs (a : Available s) (x : Session) where
  driver : DriverPipeline.State
  objects : Actions
  seq : Nat
  queued : List Head
  invariant : DriverBarrier.Invariant driver.barrier
  covered : Covered driver seq
  b : DriverPersistence.Backoff
  previous : UInt64
  tail : List Head
  historical : StoreAuthority.Historical x.store (x.bodyOf a.body.bodyId) f.qc c.members
  ok : Ready x (head a.item)
  journal : JournalReady x.disk x.frame
  cursor : CommitApply.Cursor
  now : UInt64
  release : Nat → Bool
  appendDue : CommitApply.ready cursor now release = true
  later : UInt64
  released : Nat → Bool
  count : Nat
  localQueue : List DriverFeedback.Item
  safe : DriverFeedback.Safe localQueue

/-- A serviced job carries its earlier FIFO executions and retry history.
Timed schedules construct these traces from the individual worker returns. -/
structure Work (a : Available s) (x : Session) extends WorkInputs a x where
  /-- When the target reaches the worker, its predecessor is the store tip. -/
  earlier : Drains b (head a.item :: tail) previous
    (before objects driver queued ++ head a.item :: tail) x.store.tip
  waiting : CertifiedStore.Waiting b x.store.tip (head a.item) tail x.bodyOf x.calls cursor
  captures : WorkerEmission.Captures x (head a.item) b tail later released count

structure Service (a : Available s) (_p : AtSite s) (x : Session) extends Work a x where
  turns : List DriverFeedback.Turn
  live : DriverFeedback.Live turns
  capacity : localQueue.length < DriverFeedback.opportunities turns

/-- Pass the actual emitted event through collection and input selection.
Only BlockApplied dispatch enters the decoder. -/
def dispatch (pending : List DriverFeedback.Item) (turns : List DriverFeedback.Turn) (out : Option CommitApply.Event) :=
  DriverFeedback.run (DriverFeedback.collect ⟨false,pending⟩ (out.toList.map DriverFeedback.Item.worker)) turns

def readNotice (decode : Nat → Option Update) : Option DriverFeedback.Dispatch → Option AppliedNotice.Event
  | some (.notice e) => notice decode e
  | _ => none

variable {x : Session} {a : Available s} {p : AtSite s}

def releasedQueue (w : Service a p x) :=
  enqueue w.objects false false w.queued (returned w.driver (w.objects.offer a.item) w.seq) ++ w.tail

def completion (w : Service a p x) (cursor : CommitApply.Cursor) :=
  CommitApply.run w.b p.live.applied (head a.item) .appended cursor
    (WorkerEmission.input x (head a.item) w.count w.later)

def selected (w : Service a p x) (cursor : CommitApply.Cursor) (i : Nat) :=
  (dispatch w.localQueue w.turns (completion w cursor).event)[i]?

/-- One occurrence, from persistence release to the post-validation callback.
The cursor witnesses the actual final worker transition. The dispatch index
counts FIFO opportunities, so an equal message elsewhere cannot suffice. -/
structure Completed (w : Service a p x) (v : Projection a x.config p.live) : Prop where
  certified : HonestCommitQC h f.qc.fields.view.toNat s.installed.tip.value
  released : Drains w.b (head a.item :: w.tail) w.previous (releasedQueue w) p.live.applied
  original : (x.bodyOf a.body.bodyId).head f.qc = head a.item
  aligned : x.store.tip = p.live.applied
  durable : ∃ receipt, x.disk.receipt x.frame = some (.appended receipt)
  published : CommitApply.Trace w.b p.live.applied (head a.item) (.applied x.config) {tail := w.tail}
    (WorkerEmission.marks (head a.item) w.count ++ [.applied (appliedEvent (head a.item) x.config)])
  delivered : ∃ cursor i,
    CommitApply.Trace w.b p.live.applied (head a.item) .appended cursor
      (WorkerEmission.marks (head a.item) w.count) ∧
    (completion w cursor).event = some (appliedEvent (head a.item) x.config) ∧
    i < w.turns.length ∧ DriverFeedback.opportunities (w.turns.take i) = w.localQueue.length ∧
    selected w cursor i = some (.notice (appliedEvent (head a.item) x.config)) ∧
    readNotice v.decode (selected w cursor i) = some (event a p v) ∧
    ∀ genesis height awaiting,
      (readNotice v.decode (selected w cursor i)).bind
        (fun e => HeightResume.callback v.headers CompiledValidateHeight.valid p.live e genesis height awaiting) =
      some (HeightResume.resume (updated a p v) genesis height awaiting)
  accepted : consume v.headers CompiledValidateHeight.valid p.live (event a p v) = some (writes a.body.height v.update)
  advanced : (updated a p v).applied = f.qc.fields.height
  earlierBound : p.older.length ≤ 1
  continued : ∃ tail, p.outstanding = f.qc :: tail ∧
    Run (boot p) [] (updated a p v) tail (p.acceptedBefore + p.older.length + 1)
  bounded : Bounded (updated a p v)
  duplicateRefused : consume v.headers CompiledValidateHeight.valid (updated a p v) (event a p v) = none

/-- The worker and the receiving Core need not share a clock. Their previous
heights coincide because each is the checked predecessor of the same QC. -/
theorem alignment (w : Service a p x) (v : Projection a x.config p.live) :
    x.store.tip = p.live.applied := by
  have bound := w.ok.execution.bound
  simp only [ExecutorPrepare.binds,Bool.and_eq_true,beq_iff_eq] at bound
  have stored := w.ok.next.trans (congrArg UInt64.toNat bound.1.1.1.2.symm)
  have acceptedNext := (AppliedNotice.accepted.mp (accept a p v).2.2.1).1
  change a.body.height.toNat = p.live.applied.toNat + 1 at acceptedNext
  rw [a.output.2.2.1] at acceptedNext
  exact UInt64.toNat_inj.mp (Nat.add_right_cancel (stored.trans acceptedNext))

theorem complete (w : Service a p x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item) :
    Completed w v := by
  have pool := w.ok.pool.symm.trans w.ok.storagePool
  have auth := StoreAuthority.authenticated f w.historical w.ok.execution.bound
    (by rw [← pool]; exact w.ok.execution.admitted)
  have aligned := alignment w v
  have emission := WorkerEmission.emitted w.ok auth w.journal w.waiting w.appendDue w.captures
  rw [aligned] at emission
  obtain ⟨cursor,prior,done,trace⟩ := emission
  have emitted : (completion w cursor).event = some (appliedEvent (head a.item) x.config) := by
    unfold completion
    rw [done]
  obtain ⟨i,bound,pos,delivered⟩ := DriverFeedback.deliveredAt (head a.item) x.config
    w.localQueue w.turns w.safe w.live w.capacity
  have picked : selected w cursor i = some (.notice (appliedEvent (head a.item) x.config)) := by
    unfold selected
    rw [emitted]
    exact delivered
  obtain ⟨small,decoded,ok,continued,b,once⟩ := accept a p v
  have read : readNotice v.decode (selected w cursor i) = some (event a p v) := by
    rw [picked]
    exact decoded
  refine ⟨s.installation.2.2.2,?_,original,aligned,w.journal.receipt,trace,
    ⟨cursor,i,prior,emitted,bound,pos,picked,read,?_⟩,ok,a.output.2.2.1,small,continued,b,once⟩
  · unfold releasedQueue
    rw [queueOrder _ _ _ _ _ w.invariant w.covered,List.append_assoc,List.singleton_append]
    exact aligned ▸ w.earlier
  · intro g r awaiting
    rw [read,Option.bind_some]
    exact HeightResume.callback_iff.mpr ⟨_,ok,rfl⟩

theorem immediate (w : Service a p x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item) :
    s.installed.result.emitted[a.older.length]? = some a.item ∧ Completed w v :=
  ⟨a.output.1,complete w v original⟩

/-- The original installation waits for the body. Its later arrival releases
the job passed to the same worker and feedback proof, without reinstalling. -/
theorem delayed (l : DelayedApply.Late s) (cut : AtSite s)
    (w : Service l.available cut x) (v : Projection l.available x.config cut.live)
    (original : x.bodyOf l.body.bodyId = l.native) :
    HonestCommitQC h f.qc.fields.view.toNat s.installed.tip.value ∧
    s.installed.want = some (DelayedApply.Late.requestFor s) ∧
    s.installed.result.pending = [CommitInstall.Entry.forQC s.state.tip f.qc] ∧
    (∃ r, l.receive = some r ∧ r.stored = some l.body ∧
      r.result.emitted.map head = [(x.bodyOf l.body.bodyId).head f.qc] ∧
      r.result.pending = [] ∧ r.wants l.body.hash = none) ∧
    Completed w v := by
  obtain ⟨r,received,stored,sent,empty,_,removed⟩ := l.output
  exact ⟨s.installation.2.2.2,l.waiting.1,l.waiting.2.2.1,
    ⟨r,received,stored,by rw [sent,original,l.job]; rfl,empty,removed⟩,complete w v (by rw [show l.available.body = l.body from rfl,original,l.job])⟩

/-- An awaiting reducer crossing a boundary enters the configured next
height at view zero, including when the notice has become the parent. -/
theorem Completed.boundary {w : Service a p x} {v : Projection a x.config p.live}
    (done : Completed w v) {n l} (out : v.update = .boundary n l) (g r : UInt64) :
    (HeightResume.resume (updated a p v) g r true).action =
      if p.live.tip.height = a.body.height then .enter (nextHeight a.body.height) 0 n
      else .enter (laterHeight a.body.height) 0 l := by
  rcases (HeightResume.placement done.accepted).2.2 with same | parent
  · change p.live.tip.height = a.body.height at same
    rw [if_pos same]
    exact HeightResume.boundaryCurrent done.accepted same out
  · change p.live.tip.height.toNat = a.body.height.toNat + 1 at parent
    rw [if_neg (show p.live.tip.height ≠ a.body.height by intro eq; rw [eq] at parent; omega)]
    exact HeightResume.boundaryParent done.accepted parent out

/-- Compose applications across a height entry, even when the committee or
domain changes. The next formation observes the entered height at the same
tip. Restore and intervening work must preserve these projections. The new
cut inherits startup, the remaining FIFO, and the ready consecutive slot.
Only service *after* this new installation needs a further run witness. -/
def Completed.nextCut {w : Service a p x} {v : Projection a x.config p.live}
    (done : Completed w v) {c' : Committee} {h' : History c'} {d' : VotePoolAgreement.Domain}
    {next : VoteOrigin.Formation h' d'} (site : Site next)
    (same : noticeTip site.state.tip = (updated a p v).tip)
    {g r target view cfg}
    (entry : (HeightResume.resume (updated a p v) g r true).action = .enter target view cfg)
    (current : (next.nodes next.dest).core.core.height = target)
    {live rest}
    (later : Run (afterCommit (updated a p v) site.state.tip next.qc
        (site.env.exec next.qc.fields.value.blockHash))
      (p.outstanding.tail ++ [next.qc]) live rest p.outstanding.tail.length) : AtSite site where
  tip := p.tip
  slots := p.slots
  keys := p.keys
  count := p.count
  domain := p.domain
  checked := p.checked
  prior := updated a p v
  older := p.outstanding.tail
  acceptedBefore := p.acceptedBefore + p.older.length + 1
  past := by
    obtain ⟨tail,eq,run⟩ := done.continued
    rw [eq]
    exact run
  cfg := cfg
  same := same
  consecutive := by
    have height : site.state.tip.height = p.live.tip.height := congrArg Tip.height same
    have entered := HeightResume.entered done.accepted entry
    rw [height,(formationGate next).2.1,current,entered.2.1]
  ready := by
    have ready := (HeightResume.entered done.accepted entry).2.2.2.1
    rw [HeightResume.entryPrune] at ready
    rw [(formationGate next).2.1,current]
    exact ready
  live := live
  outstanding := rest
  intervening := later

end Sumeragi.NodeApplication
