import Sumeragi.NodeApplication

/-! Connect the height selected by BlockApplied to the next receiver's
actual quorum computation. This covers an eligible proxy or stage-two
receiver, empty pools, and a serviced burst of canonical Commit shares
from the selected committee in a stable, quiet round. -/
namespace Sumeragi.CommitteeHandoff

open NodeApplication CertifiedApply VotePool VoteAuthentication AppliedNotice

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteOrigin.Formation h d} {site : Site f} {a : Available site}
  {p : AtSite site} {session : NativeApply.Session}

/-- Primitive inputs to the next height, including arrival of distinct votes
and an available aggregate backend. The result certificate is computed from
those votes. The round uses the canonical encoding of the selected epoch and its context. -/
structure Burst (r : ReceivedQuorum.Receiver) where
  first : Vote
  more : List Vote
  fit : Fits r.config.committee.length (first :: more) first.fields
  valid : ∀ vote ∈ first :: more, ReceiveVote.Valid r.config vote
  eligible : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)
  high : blocked r.site.high first = false
  aggregate : Aggregate
  canAggregate : CanAggregate aggregate (first :: more)
  raiseStage : ReceivedQuorum.Raise
  peer : Vote → Nat
  admission : VoteIngress.Admission
  encode : Vote → List UInt8
  decode : List UInt8 → Option Vote
  gates : admission.gateOpen = true ∧ admission.alive = true ∧ admission.lockAcquired = true ∧
    admission.stillOpen = true ∧ admission.stillAlive = true
  frames : ∀ v ∈ first :: more, decode (encode v) = some v ∧
    v.fields.instanceId = admission.instanceId ∧ peer v ∉ admission.own
  queue : VoteIngress.Queue Vote
  emptyQueue : queue.rows = []
  every : Nat
  capacity : quorum r.config.committee.length ≤ admission.cap

/-- The applied header stores an identity for the full context. Encoding the
number and context uses precisely the verifier's signing-field projection. -/
def epochBytes (id : EpochId) (context : VotePreimage.Hash32) :=
  byteIdentity (VotePreimage.be64 id.number ++ context.toList)

theorem epochBound {id other : EpochId} {ctx ctx' : VotePreimage.Hash32}
    (left : id.context = byteIdentity ctx.toList) (right : other.context = byteIdentity ctx'.toList)
    (equal : epochBytes id ctx = epochBytes other ctx') : id = other := by
  obtain ⟨nums,bytes⟩ := List.append_inj (byteIdentity_injective equal) (by simp [VotePreimage.be64_length])
  exact EpochId.mk.injEq .. |>.mpr ⟨VotePreimage.be64_eq_iff.mp nums,left.trans ((congrArg byteIdentity bytes).trans right.symm)⟩

/-- Fresh receiver projection after entry and restore. The core height, view,
committee and epoch come from the actual entry. Local status, topology,
verification and the complete epoch representation are external projections. -/
def receiver (prior : ReceivedQuorum.Receiver) (tip target view : UInt64) (cfg : Config)
    (context : VotePreimage.Hash32) : ReceivedQuorum.Receiver :=
  {prior with
    core := {prior.core with height := target, view := view, high := none, votes := empty}
    config := {prior.config with committee := cfg.committee, epoch := epochBytes cfg.epoch.id context}
    tip := tip
    awaiting := false}

/-- No premise assumes that the new committee formed a QC. Formation,
installation, certification and extension of the existing application FIFO
follow from admission of the exact quorum at the height chosen by entry. -/
theorem successor {w : Service a p session} {v : Projection a session.config p.live}
    (done : Completed w v) {g round target view cfg}
    (entry : (HeightResume.resume (updated a p v) g round true).action = .enter target view cfg)
    (localState : CommitInstall.State) (env : CommitInstall.Env)
    (same : noticeTip localState.tip = (updated a p v).tip)
    (base : ReceivedQuorum.Receiver) (awake : base.halted = false)
    (context : VotePreimage.Hash32) (projected : cfg.epoch.id.context = byteIdentity context.toList)
    (b : Burst (receiver base localState.tip.height target view cfg context))
    {nextCommittee : Committee} {nextHistory : History nextCommittee}
    (members : cfg.committee = nextCommittee.members)
    {backend log} (uses : base.config.verify = verify backend)
    {reached : VoteOrigin.Reached}
    (origin : VoteOrigin.HonestOrigin nextCommittee
      (domain (receiver base localState.tip.height target view cfg context)) backend log reached)
    (recorded : Recorded nextHistory (domain (receiver base localState.tip.height target view cfg context)) log)
    (arrivals : ∀ y ∈ b.first :: b.more,
      VoteOrigin.Seen reached (receiver base localState.tip.height target view cfg context) y)
    (height : b.first.fields.height = target) (atView : b.first.fields.view = view)
    (kind : b.first.fields.kind = .commit) :
    let rx := receiver base localState.tip.height target view cfg context
    let k := quorum cfg.committee.length
    ∃ queued order qc,
      IngressQuorum.admitBurst b.decode b.admission b.queue
        ((b.first :: b.more).map fun z => (b.peer z,b.encode z)) = some queued ∧
      VoteIngress.drain b.every queued k = order.map (IngressQuorum.envelope b.peer) ∧
      ReceivedQuorum.run rx b.aggregate b.raiseStage b.peer 0 empty order = some (k,qc) ∧
      CommitInstall.commitHeight env localState rx.awaiting rx.core.height .formed false qc =
        some (CommitInstall.install env localState qc) ∧
      HonestCommitQC nextHistory qc.fields.view.toNat qc.fields.value ∧
      (∀ (other : EpochId) (ctx : VotePreimage.Hash32), other.context = byteIdentity ctx.toList →
        qc.fields.epoch = epochBytes other ctx → cfg.epoch.id = other) ∧
      TipWindow.Run (boot p) [] (TipWindow.afterCommit (updated a p v) localState.tip qc
        (env.exec qc.fields.value.blockHash)) (p.outstanding.tail ++ [qc])
        (p.acceptedBefore + p.older.length + 1) := by
  have entered := HeightResume.entered done.accepted entry
  have sameHeight : localState.tip.height = p.live.tip.height := congrArg Tip.height same
  have consecutive : localState.tip.height.toNat + 1 = target.toNat := by rw [sameHeight,entered.2.1]
  have ahead : localState.tip.height < b.first.fields.height := by
    apply UInt64.lt_iff_toNat_lt.mpr
    rw [height,← consecutive]
    omega
  obtain ⟨queued,order,qc,admitted,_,drained,formed,fields,cert⟩ :=
    VoteOrigin.burstCertificate (receiver base localState.tip.height target view cfg context) members uses origin recorded
      b.aggregate b.raiseStage b.peer b.first b.more b.fit b.valid arrivals ⟨awake,ahead,height,rfl,(ReceiveVote.near_iff _ _).mpr (by rw [atView]; exact ⟨by simp [receiver],by simp [receiver]⟩)⟩
      b.eligible b.high b.canAggregate b.admission b.decode b.encode b.gates b.frames b.queue b.every b.emptyQueue b.capacity
  have qheight := congrArg Fields.height fields |>.trans height
  have qkind := congrArg Fields.kind fields |>.trans kind
  refine ⟨queued,order,qc,admitted,drained,formed,
    CommitInstall.commits_iff.mpr ⟨rfl,qkind,qheight,Or.inl rfl,rfl⟩,?_,?_,?_⟩
  · rw [fields]
    simpa [VotePoolAgreement.event,kind,HonestCommitQC] using cert
  · intro other ctx consistent equal
    have domainEq := (b.valid b.first (by simp)).2.1
    exact epochBound projected consistent ((congrArg Fields.epoch fields).trans domainEq |>.symm.trans equal)
  · obtain ⟨tail,eq,run⟩ := done.continued
    have ready := entered.2.2.2.1
    rw [HeightResume.entryPrune] at ready
    rw [eq]
    exact run.commit _ _ _ cfg same qkind (qheight.symm ▸ consecutive) (qheight.symm ▸ ready)

end Sumeragi.CommitteeHandoff
