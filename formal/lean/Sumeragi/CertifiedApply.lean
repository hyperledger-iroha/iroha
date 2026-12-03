import Sumeragi.CommitInstall
import Sumeragi.CommitWorker
import Sumeragi.AppliedNotice
import Sumeragi.VoteAuthentication
import Sumeragi.DriverPipeline

/-! A locally formed CommitQC, the original queued body and the live applied
notice. Object identities retain the complete Rust action, body, header and
applied configuration across the interfaces. Queue service, actual successful
worker replies, validated configuration and live event delivery are explicit. -/
namespace Sumeragi.CertifiedApply
open VoteAuthentication (Formation)
open CommitInstall (Body Applied)
open DriverBarrier (Action)
variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}

def witnessLimit : Nat := 2048

def head (a : Applied) : CommitApply.Head :=
  ⟨a.body.height,a.body.headerId,a.body.bodyId,a.qc⟩

/-- The node holds the full Action. Its abstract identity round-trips to that
same value. The byte accounting reads the body-owned lengths. -/
structure Actions where
  id : Applied → Nat
  read : Nat → Option Applied
  original : ∀ a, read (id a) = some a
  payload : Body → UInt64
  availability : Body → UInt64

def Actions.offer (objects : Actions) (a : Applied) : Action :=
  {kind := .CommitBlock, id := objects.id a,
   bytes := min (2^64-1) ((objects.payload a.body).toNat + (objects.availability a.body).toNat + witnessLimit)}

def Actions.readHead (objects : Actions) (a : Action) : Option CommitApply.Head :=
  if a.kind == .CommitBlock then (objects.read a.id).map head else none

theorem readOffered (objects : Actions) (a : Applied) :
    objects.readHead (objects.offer a) = some (head a) := by simp [Actions.readHead,Actions.offer,objects.original]

/-- The reached install site is at this receiver's pre-install tip. Core's
current height/awaiting gate comes independently from the returned certificate. -/
structure Site (f : Formation h d) where
  env : CommitInstall.Env
  state : CommitInstall.State
  tipHeight : state.tip.height = (f.nodes f.dest).core.tip
  kind : f.qc.fields.kind = .commit

theorem formationGate (f : Formation h d) :
    (f.nodes f.dest).core.awaiting = false ∧ f.qc.fields.height = (f.nodes f.dest).core.core.height ∧
      (f.nodes f.dest).core.tip < f.qc.fields.height := by
  have yes : (ReceivedQuorum.step (f.nodes f.dest).core f.agg f.raiseStage f.pool f.sender f.vote).2 = some f.qc := by
    simpa only [VoteExchange.certificateAt,f.path.serviced,Option.bind_some,VoteIngress.Envelope] using f.formed
  obtain ⟨_,ahead,current,awake,_,same,_⟩ := ReceivedQuorum.formed
    (by simpa only [f.members] using f.held) (by simpa only [f.members] using f.reentry) yes
  exact ⟨awake,same ▸ current,same ▸ ahead⟩

def Site.installed {f : Formation h d} (site : Site f) := CommitInstall.install site.env site.state f.qc

theorem Site.installation {f : Formation h d} (site : Site f) :
    let rx := (f.nodes f.dest).core
    CommitInstall.commitHeight site.env site.state rx.awaiting rx.core.height .formed false f.qc = some site.installed ∧
    site.state.tip.height < site.installed.tip.height ∧ site.installed.tip.commitQC = some f.qc ∧
    Certified h (.commit f.qc.fields.view.toNat site.installed.tip.value) := by
  obtain ⟨awake,current,ahead⟩ := formationGate f
  obtain ⟨same,_,cert⟩ := f.certified
  rw [← same] at cert
  exact ⟨CommitInstall.commits_iff.mpr ⟨awake,site.kind,current,Or.inl rfl,rfl⟩,
    site.tipHeight ▸ ahead,rfl,by simpa [VotePoolAgreement.event,site.kind,Site.installed,CommitInstall.install,
      CommitInstall.Tip.fromQC] using cert⟩

/-- Two independently formed and installed tips in one committee/domain
agree across views on both block and execution digests. Bodies may still be pending. -/
theorem installedAgreement (rules : HonestRules h) {fa fb : Formation h d} (a : Site fa) (b : Site fb) :
    a.installed.tip.value = b.installed.tip.value :=
  VoteAuthentication.commitAgreement rules fa fb a.kind b.kind

/-- All older entries and this exact authenticated body are available. -/
structure Available {f : Formation h d} (s : Site f) where
  body : Body
  older : List (CommitInstall.Entry × Body)
  queue : s.state.pending = older.map Prod.fst
  ready : CommitInstall.Ready s.state.blocks (older ++ [(CommitInstall.Entry.forQC s.state.tip f.qc,body)])
  authenticated : Body → Prop
  custody : CommitInstall.Stored authenticated s.state.blocks

def Available.item {f : Formation h d} {s : Site f} (a : Available s) : Applied := ⟨a.body,f.qc⟩

theorem Available.output {f : Formation h d} {s : Site f} (a : Available s) :
    s.installed.result.emitted[a.older.length]? = some a.item ∧
    a.body.hash = f.qc.fields.value.blockHash ∧ a.body.height = f.qc.fields.height ∧
      a.body.parent = s.state.tip.value ∧ a.authenticated a.body := by
  obtain ⟨_,output,_,_⟩ := CommitInstall.commitProgress s.env s.state _ false f.qc a.body a.older a.queue
    s.kind rfl a.ready
  have mem : (CommitInstall.Entry.forQC s.state.tip f.qc,a.body) ∈
      a.older ++ [(CommitInstall.Entry.forQC s.state.tip f.qc,a.body)] := by simp
  obtain ⟨found,ok⟩ := a.ready.2 _ _ mem
  obtain ⟨bh,auth⟩ := a.custody _ _ found
  obtain ⟨height,parent⟩ := CommitInstall.matchesHeader_iff.mp ok
  exact ⟨by simp [Site.installed,output,Available.item],
    bh,height,parent,auth⟩

theorem protectedOffer (objects : Actions) (item : Applied) :
    DriverBarrier.protectedEffect (objects.offer item) = true := (DriverBarrier.protected_iff _).mpr (Or.inl rfl)

/-- A pending safety record holds this occurrence even if its byte charge
exceeds the pressure limits. Earlier protected occurrences stay in order. -/
theorem held {driver : DriverPipeline.State} (objects : Actions) (item : Applied) {p}
    (waiting : driver.barrier.pending = some p) :
    let a := objects.offer item
    let routed := DriverPipeline.routeHeld driver a
    routed.2 = none ∧ DriverBarrier.protectedHeld routed.1.barrier = DriverBarrier.protectedHeld driver.barrier ++ [a] := by
  have put := DriverBarrier.heldOnAdmit driver.barrier p (objects.offer item) waiting (by rfl)
  simp [DriverPipeline.routeHeld,put,DriverBarrier.protectedHeld_hold,protectedOffer]

/-- The optional emitted effects of the immediate route or of the next
successful file completion. A covered sequence is measured by the writer. -/
def returned (driver : DriverPipeline.State) (a : Action) (seq : Nat) : List Action :=
  let (after,now) := DriverPipeline.routeHeld driver a
  match now with | some effect => [effect] | none => (DriverPipeline.completeOk after seq).2

def Covered (driver : DriverPipeline.State) (seq : Nat) :=
  ∀ p, driver.barrier.pending = some p → (DriverPersistence.accepted driver.writes seq).isSome = true ∧ p ≤ seq

theorem released (driver : DriverPipeline.State) (objects : Actions) (item : Applied) (seq : Nat)
    (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq) :
    let a := objects.offer item
    (returned driver a seq).filter DriverBarrier.protectedEffect =
      match driver.barrier.pending with
      | none => [a]
      | some _ => DriverBarrier.protectedHeld driver.barrier ++ [a] := by
  cases wait : driver.barrier.pending with
  | none => simp [returned,DriverPipeline.routeHeld,DriverBarrier.admit,wait,protectedOffer]
  | some p =>
    let a := objects.offer item
    have put := DriverBarrier.heldOnAdmit driver.barrier p a wait (by rfl)
    obtain ⟨flight,water⟩ := covered p wait
    have ack : (DriverPersistence.done driver.writes seq).durable = seq := by
      cases found : DriverPersistence.accepted driver.writes seq with
      | none => simp [found] at flight
      | some entry => simp [DriverPersistence.done,found]
    have inv : DriverBarrier.Invariant (DriverBarrier.hold driver.barrier p a) := by
      simpa only [put] using DriverBarrier.admitInvariant driver.barrier a invariant
    have out := (DriverBarrier.releasePending (DriverBarrier.hold driver.barrier p a) p seq inv
      ((DriverBarrier.holdPending ..).trans wait) water).1
    change (returned driver a seq).filter _ = _
    simp only [returned,DriverPipeline.routeHeld,put,DriverPipeline.completeOk]
    change (DriverBarrier.release _ (DriverPersistence.done driver.writes seq).durable).2.filter _ = _
    rw [ack,out]
    exact (DriverBarrier.protectedHeld_hold driver.barrier p a).trans (by simp [a,protectedOffer])

/-- Kernel::effect suppresses this work after publication recovery. ExecSched
also drops a new commit when halted. Other action kinds have no commit-queue
projection here. -/
def enqueue (objects : Actions) (recovery halted : Bool) (queue : List CommitApply.Head)
    (effects : List Action) : List CommitApply.Head :=
  effects.foldl (fun q a => if recovery then q else
    match objects.readHead a with | some h => CommitApply.commit halted q h | none => q) queue

private theorem enqueue_eq (objects : Actions) (queue : List CommitApply.Head) (effects : List Action) :
    enqueue objects false false queue effects = queue ++ effects.filterMap objects.readHead := by
  induction effects generalizing queue with
  | nil => simp [enqueue]
  | cons a xs ih =>
    simp only [enqueue,Bool.false_eq_true,if_false,List.foldl_cons] at ih ⊢
    cases found : objects.readHead a with
    | none => simpa [found] using ih queue
    | some x => simpa [found,CommitApply.commit,List.append_assoc] using ih (queue ++ [x])

private theorem filterHeads (objects : Actions) (effects : List Action) :
    (effects.filter DriverBarrier.protectedEffect).filterMap objects.readHead = effects.filterMap objects.readHead := by
  induction effects with
  | nil => rfl
  | cons a xs ih =>
    by_cases keep : DriverBarrier.protectedEffect a = true
    · simp [keep,List.filterMap_cons,ih]
    · have k : a.kind ≠ .CommitBlock := fun eq => keep ((DriverBarrier.protected_iff _).mpr (Or.inl eq))
      have skip : objects.readHead a = none := by simp [Actions.readHead,k]
      simp [keep,skip,ih]

def before (objects : Actions) (driver : DriverPipeline.State) (prior : List CommitApply.Head) :=
  prior ++ (if driver.barrier.pending.isSome then DriverBarrier.protectedHeld driver.barrier else []).filterMap objects.readHead

/-- The protected occurrence is last among these released commits, even if
the same body and certificate were also present among earlier jobs. -/
theorem queueOrder (driver : DriverPipeline.State) (objects : Actions) (seq : Nat) (prior : List CommitApply.Head)
    (item : Applied) (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq) :
    enqueue objects false false prior (returned driver (objects.offer item) seq) =
      before objects driver prior ++ [head item] := by
  rw [enqueue_eq,← filterHeads,released driver objects item seq invariant covered]
  cases wait : driver.barrier.pending <;> simp [before,wait,readOffered,List.append_assoc]

def noticeTip (t : CommitInstall.Tip) : AppliedNotice.Tip :=
  ⟨t.height,t.value.blockHash,t.prev.map Value.blockHash⟩

/-- The complete installed block is still the tip or exactly one later
installation has rotated its hash into the live tip's previous value. -/
inductive LiveTip (installed : CommitInstall.Tip) : AppliedNotice.Tip → Prop where
  | current : LiveTip installed (noticeTip installed)
  | parent (child : VotePool.QC) (exec : Option CommitInstall.Execution)
      (isCommit : child.fields.kind = .commit)
      (next : installed.height.toNat + 1 = child.fields.height.toNat) :
      LiveTip installed (noticeTip (installed.fromQC child exec))

theorem LiveTip.accepts {t live} {e : AppliedNotice.Event} (anchor : LiveTip t live) (height : e.height = t.height)
    (hash : e.blockHash = t.value.blockHash) : AppliedNotice.committed live e = true := by
  apply (AppliedNotice.committed_iff ..).mpr
  cases anchor with
  | current => exact Or.inl ⟨height,hash⟩
  | parent child exec isCommit next =>
    exact Or.inr ⟨(congrArg (fun z : UInt64 => z.toNat + 1) height).trans next,congrArg some hash.symm⟩

def notice (decodeConfig : Nat → Option AppliedNotice.Update) : CommitApply.Event → Option AppliedNotice.Event
  | .blockApplied height hash header config => (decodeConfig config).map (fun u => ⟨height,hash,header,u⟩)
  | _ => none

/-- Configuration/header identities are those of the published result. Core
consumes the notice while the installed tip is live, in applied-height order. -/
structure Delivery {f : Formation h d} {s : Site f} (a : Available s) where
  configId : Nat
  decode : Nat → Option AppliedNotice.Update
  update : AppliedNotice.Update
  config : decode configId = some update
  headers : AppliedNotice.Headers
  headerHeight : headers.height a.body.headerId = a.body.height
  headerHash : headers.hash a.body.headerId = a.body.hash
  valid : AppliedNotice.Config → Bool
  live : AppliedNotice.State
  tip : LiveTip s.installed.tip live.tip
  next : a.body.height.toNat = live.applied.toNat + 1
  changes : List (UInt64 × AppliedNotice.Slot)
  allowed : AppliedNotice.updates valid live.slots a.body.height a.body.height (headers.epoch a.body.headerId)
    update = some changes

def Delivery.event {f : Formation h d} {s : Site f} {a : Available s} (n : Delivery a) : AppliedNotice.Event :=
  ⟨a.body.height,f.qc.fields.value.blockHash,a.body.headerId,n.update⟩

theorem Delivery.consumed {f : Formation h d} {s : Site f} {a : Available s} (n : Delivery a) :
    notice n.decode (CommitApply.appliedEvent (head a.item) n.configId) = some n.event ∧
      AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
      (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  obtain ⟨_,bh,height,_,_⟩ := a.output
  have commit : AppliedNotice.committed n.live.tip n.event = true := n.tip.accepts height rfl
  refine ⟨by simp [notice,CommitApply.appliedEvent,head,Available.item,n.config,Delivery.event],
    AppliedNotice.accepted.mpr ⟨n.next,n.headerHeight,n.headerHash.trans bh,commit,?_⟩,rfl⟩
  simpa only [Delivery.event,n.headerHeight] using n.allowed

/-- Successful service of complete heads preceding the selected suffix. Each
worker session keeps the actual remaining FIFO and advances its applied watermark
to the head it published. The scheduler is at a fresh head on entry. -/
inductive ServicePrefix (backoff : DriverPersistence.Backoff) (suffix : List CommitApply.Head) :
    UInt64 → List CommitApply.Head → UInt64 → Prop where
  | ready (previous : UInt64) : ServicePrefix backoff suffix previous suffix previous
  | next {previous h tail last} (cfg : Nat)
      (applied : CommitApply.Trace backoff previous h (.applied cfg) {tail}
        [.checked h,.durable h,.applied (CommitApply.appliedEvent h cfg)])
      (rest : ServicePrefix backoff suffix h.height tail last) :
      ServicePrefix backoff suffix previous (h :: tail) last

def servedWatermark (previous : UInt64) (heads : List CommitApply.Head) :=
  heads.foldl (fun _ h => h.height) previous

theorem servicePrefix (b : DriverPersistence.Backoff) (cfg : CommitApply.Head → Nat)
    (previous : UInt64) (pre suffix : List CommitApply.Head) :
    ServicePrefix b suffix previous (pre ++ suffix) (servedWatermark previous pre) := by
  induction pre generalizing previous with
  | nil => exact .ready previous
  | cons h rest ih =>
    exact .next (cfg h) (CommitApply.successfulTrace b previous h (rest ++ suffix) (cfg h)) (ih h.height)

/-- A fresh record of a real BlockApplied event carries this certified body's
actual identities and requires both prior successful checks in its own session. -/
theorem observed {f : Formation h d} {s : Site f} (a : Available s) (n : Delivery a)
    {b previous phase cursor log input height hash header}
    (history : CommitApply.Trace b previous (head a.item) phase cursor log)
    (obs : (CommitApply.run b previous (head a.item) phase cursor input).event =
      some (.blockApplied height hash header n.configId)) :
    let result := CommitApply.run b previous (head a.item) phase cursor input
    Certified h (.commit f.qc.fields.view.toNat s.installed.tip.value) ∧
    height = a.body.height ∧ hash = f.qc.fields.value.blockHash ∧ header = a.body.headerId ∧
    [CommitApply.Mark.checked (head a.item),.durable (head a.item),
      .applied (CommitApply.appliedEvent (head a.item) n.configId)].Sublist (log ++ result.edge.marks (head a.item)) ∧
    notice n.decode (.blockApplied height hash header n.configId) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes := by
  obtain ⟨_,heightEq,hashEq,headerEq,order⟩ := CommitApply.observedApplied history obs
  exact ⟨s.installation.2.2.2,heightEq,hashEq,headerEq,order,
    heightEq ▸ hashEq ▸ headerEq ▸ n.consumed.1,n.consumed.2.1⟩

/-- Once earlier queued heads are serviced, three matched poll/reply pairs
carry this head's verified result, durable append and published configuration
to the live Core. The batch service and worker outcomes constitute the exhibited
successful execution; the network, disk and application need to supply them. -/
theorem applied {f : Formation h d} {s : Site f} (a : Available s) (n : Delivery a)
    (driver : DriverPipeline.State) (objects : Actions) (seq : Nat)
    (prior : List CommitApply.Head)
    (invariant : DriverBarrier.Invariant driver.barrier) (covered : Covered driver seq)
    (backoff : DriverPersistence.Backoff) (previous : UInt64) (priorConfig : CommitApply.Head → Nat)
    (watermark : servedWatermark previous (before objects driver prior) = n.live.applied)
    (backend : CommitWorker.Backend) (prepared : backend.prepare (head a.item) = .ok (some f.qc.fields.value.result))
    (stored : backend.append (head a.item) = .stored) (published : backend.publish (head a.item) = .ok n.configId) :
    Certified h (.commit f.qc.fields.view.toNat s.installed.tip.value) ∧
    s.installed.result.emitted[a.older.length]? = some a.item ∧
    enqueue objects false false prior (returned driver (objects.offer a.item) seq) = before objects driver prior ++ [head a.item] ∧
    ServicePrefix backoff [head a.item] previous (enqueue objects false false prior (returned driver (objects.offer a.item) seq))
      n.live.applied ∧
    CommitApply.Trace backoff n.live.applied (head a.item) (.applied n.configId) {}
      [.checked (head a.item),.durable (head a.item),.applied (CommitApply.appliedEvent (head a.item) n.configId)] ∧
    CommitWorker.eventOf backend (head a.item) backoff n.live.applied [] = some (CommitApply.appliedEvent (head a.item) n.configId) ∧
    notice n.decode (CommitApply.appliedEvent (head a.item) n.configId) = some n.event ∧
    AppliedNotice.consume n.headers n.valid n.live n.event = some n.changes ∧
    (AppliedNotice.publish n.live n.event (some n.changes)).applied = a.body.height := by
  have ordered := queueOrder driver objects seq prior a.item invariant covered
  refine ⟨s.installation.2.2.2,a.output.1,ordered,?_,
    CommitApply.successfulTrace backoff n.live.applied (head a.item) [] n.configId,CommitWorker.eventOf_eq backend (head a.item) backoff n.live.applied []
      n.configId prepared stored published,n.consumed⟩
  rw [ordered,← watermark]
  exact servicePrefix backoff priorConfig previous (before objects driver prior) [head a.item]

end Sumeragi.CertifiedApply
