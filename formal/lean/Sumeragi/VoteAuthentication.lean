import Sumeragi.VoteExchange
import Sumeragi.VotePreimage
import Sumeragi.IngressQuorum

/-! Interpret the receiver's opaque identities with complete signing bytes.
The external signature backend attributes verified bytes to an original event
under the selected committee key. Equality of signing fields is proved here. -/
namespace Sumeragi.VoteAuthentication
open VotePreimage (Hash32)

/-- Injective identity for an entire byte string, including its length. -/
def byteIdentity : List UInt8 → Nat
  | [] => 0
  | b :: bs => byteIdentity bs * 256 + b.toNat + 1

theorem byteIdentity_injective {a b : List UInt8} (eq : byteIdentity a = byteIdentity b) : a = b := by
  induction a generalizing b with
  | nil => cases b <;> simp_all [byteIdentity]
  | cons x xs ih =>
    cases b with
    | nil => simp [byteIdentity] at eq
    | cons y ys =>
      simp only [byteIdentity] at eq
      have bx := x.toNat_lt
      have by' := y.toNat_lt
      have same : x.toNat = y.toNat := by omega
      exact List.cons.injEq .. |>.mpr ⟨UInt8.toNat_inj.mp same, ih (by omega)⟩

def project (v : VotePreimage.Fields) : VotePool.Fields :=
  ⟨v.kind,byteIdentity v.instanceId.toList,byteIdentity (VotePreimage.be64 v.epoch ++ v.epochContext.toList),v.height,v.view,
    ⟨byteIdentity v.blockHash.toList,byteIdentity v.result.toList⟩⟩

theorem project_injective {a b : VotePreimage.Fields} (eq : project a = project b) : a = b := by
  simp only [project,VotePool.Fields.mk.injEq,Value.mk.injEq] at eq
  obtain ⟨kind,inst,epoch,height,view,block,result⟩ := eq
  obtain ⟨ep,ctx⟩ := List.append_inj (byteIdentity_injective epoch) (by simp [VotePreimage.be64_length])
  exact VotePreimage.Fields.ext kind (Vector.toList_inj.mp (byteIdentity_injective inst))
    (VotePreimage.be64_eq_iff.mp ep) (Vector.toList_inj.mp ctx) height view
    (Vector.toList_inj.mp (byteIdentity_injective block)) (Vector.toList_inj.mp (byteIdentity_injective result))

/-- At the byte/identity interface Rust already holds these concrete fields.
Only representable abstract inputs have a concrete packet. -/
private noncomputable def concrete (v : VotePool.Fields) : Option VotePreimage.Fields := by
  classical
  exact if h : ∃ f, project f = v then some h.choose else none

private theorem concrete_iff {v f} : concrete v = some f ↔ project f = v := by
  classical
  unfold concrete
  split
  · rename_i h
    constructor
    · intro equal
      exact Option.some.inj equal ▸ h.choose_spec
    · intro same
      exact congrArg some (project_injective (h.choose_spec.trans same.symm))
  · grind

abbrev Backend := Nat → List UInt8 → Nat → Bool
abbrev Log := Nat → Nat → Option (VotePreimage.Fields × Nat)

noncomputable def verify (backend : Backend) (key : Nat) (v : VotePool.Fields) (sig : Nat) : Bool :=
  (concrete v).any (fun fields => backend key (VotePreimage.encode fields) sig)

theorem verify_project (backend : Backend) (key : Nat) (v : VotePreimage.Fields) (sig : Nat) :
    verify backend key (project v) sig = backend key (VotePreimage.encode v) sig := by
  simp [verify,concrete_iff.mpr (rfl : project v = project v)]

/-- Cryptographic authenticity is stated on the bytes the key actually signed. -/
def Original (backend : Backend) (log : Log) : Prop :=
  ∀ key bytes sig, backend key bytes sig = true →
    ∃ t original, log key t = some (original,sig) ∧ VotePreimage.encode original = bytes

def Recorded {c : Committee} (h : History c) (d : VotePoolAgreement.Domain) (log : Log) : Prop :=
  ∀ key t f sig, log key t = some (f,sig) → d.matches (project f) →
    h.events key t = VotePoolAgreement.event (project f)

def domain (r : ReceivedQuorum.Receiver) : VotePoolAgreement.Domain :=
  ⟨r.config.instanceId,r.config.epoch,r.core.height⟩

/-- A receiver that verified the bytes of the concrete vote discharges the
history premise of local certificate agreement for its installed domain. -/
theorem authenticated {c : Committee} {h : History c} {backend : Backend} {log : Log}
    (r : ReceivedQuorum.Receiver) (members : r.config.committee = c.members)
    (uses : r.config.verify = verify backend) (auth : Original backend log) (recorded : Recorded h (domain r) log) :
    VotePoolAgreement.Authenticated h (domain r) r.authentic := by
  intro vote valid
  obtain ⟨height,instanceId,epoch,key,slot,accepted⟩ := valid
  rw [uses] at accepted
  cases fields : concrete vote.fields with
  | none => simp [verify,fields] at accepted
  | some f =>
    have ok : backend key (VotePreimage.encode f) vote.sig = true := by simpa [verify,fields] using accepted
    obtain ⟨t,original,signed,sameBytes⟩ := auth _ _ _ ok
    have same := VotePreimage.encode_eq_iff.mp sameBytes
    have group : (domain r).matches (project original) := by
      rw [same,concrete_iff.mp fields]
      exact ⟨instanceId,epoch,height⟩
    have exactly := recorded _ _ _ _ signed group
    rw [same,concrete_iff.mp fields] at exactly
    exact ⟨⟨instanceId,epoch,height⟩,key,members ▸ slot,t,exactly⟩

/-- One published packet and the local certificate actually returned when its
remote occurrence was serviced. Other receivers may use different queues,
backends, local pools and signer sets. -/
structure Formation {c : Committee} (h : History c) (d : VotePoolAgreement.Domain) where
  tx : VoteExchange.Dispatch
  link : VoteExchange.Link
  nodes : Nat → VoteExchange.Endpoint
  dest : Nat
  sender : Nat
  vote : VotePool.Vote
  bytes : List UInt8
  turn : Nat
  path : VoteExchange.Passage tx link nodes dest sender vote bytes turn
  members : (nodes dest).core.config.committee = c.members
  installed : domain (nodes dest).core = d
  backend : Backend
  log : Log
  usesBackend : (nodes dest).core.config.verify = verify backend
  original : Original backend log
  recorded : Recorded h d log
  pool : VotePool.Pool
  agg : VotePool.Aggregate
  raiseStage : ReceivedQuorum.Raise
  held : VotePool.Custody c.members.length pool (nodes dest).core.authentic
  reentry : ∀ p s, VotePool.Custody c.members.length p (nodes dest).core.authentic →
    VotePool.Custody c.members.length (raiseStage p s).1 (nodes dest).core.authentic
  qc : VotePool.QC
  formed : let q := VoteExchange.queued (nodes dest) sender vote
    VoteExchange.certificateAt (nodes dest).core agg raiseStage pool
      (VoteIngress.drain (nodes dest).every q q.rows.length) turn = some qc

theorem Formation.certified {c : Committee} {h : History c} {d} (f : Formation h d) :
    f.qc.fields = f.vote.fields ∧ d.matches f.vote.fields ∧ Certified h (VotePoolAgreement.event f.vote.fields) := by
  have recorded : Recorded h (domain (f.nodes f.dest).core) f.log := by rw [f.installed]; exact f.recorded
  have auth := authenticated (f.nodes f.dest).core f.members f.usesBackend f.original recorded
  rw [f.installed] at auth
  exact f.path.certified f.members auth f.held f.reentry f.formed

/-- Two received CommitQCs at the same instance, complete epoch and height
agree across views, even with different last votes and aggregation backends. -/
theorem commitAgreement {c : Committee} {h : History c} {d} (rules : HonestRules h)
    (a b : Formation h d) (left : a.qc.fields.kind = .commit) (right : b.qc.fields.kind = .commit) :
    a.qc.fields.value = b.qc.fields.value := by
  obtain ⟨af,_,ac⟩ := a.certified
  obtain ⟨bf,_,bc⟩ := b.certified
  rw [← af] at ac
  rw [← bf] at bc
  exact Sumeragi.agreement rules (by simpa [VotePoolAgreement.event,left,CommitQC] using ac)
    (by simpa [VotePoolAgreement.event,right,CommitQC] using bc)

/-- The agreement conclusion at the Rust byte-array boundary, including
certificates whose views or sets of contributing keys differ. -/
theorem commitBytes {c : Committee} {h : History c} {d} (rules : HonestRules h)
    (a b : Formation h d) {left right : VotePreimage.Fields}
    (leftQC : a.qc.fields = project left) (rightQC : b.qc.fields = project right)
    (lc : left.kind = .commit) (rc : right.kind = .commit) :
    left.blockHash = right.blockHash ∧ left.result = right.result := by
  have agree := commitAgreement rules a b (by simpa [leftQC,project] using lc) (by simpa [rightQC,project] using rc)
  rw [leftQC,rightQC] at agree
  obtain ⟨block,result⟩ := Value.mk.inj agree
  exact ⟨Vector.toList_inj.mp (byteIdentity_injective block),Vector.toList_inj.mp (byteIdentity_injective result)⟩

/-- From a burst of actual incoming frame bytes to the protocol certificate.
The same signed votes are admitted, drained in peer order and verified by the
receiver. The exact quorum is derived from empty custody on the final turn. -/
theorem burstCertificate {c : Committee} {h : History c} (r : ReceivedQuorum.Receiver)
    (members : r.config.committee = c.members) {backend log} (uses : r.config.verify = verify backend)
    (auth : Original backend log) (recorded : Recorded h (domain r) log)
    (agg : VotePool.Aggregate) (raiseStage : ReceivedQuorum.Raise)
    (peer : VotePool.Vote → Nat) (x : VotePool.Vote) (xs : List VotePool.Vote)
    (fit : VotePool.Fits r.config.committee.length (x::xs) x.fields)
    (valid : ∀ y ∈ x::xs, ReceiveVote.Valid r.config y)
    (current : r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧ r.awaiting = false ∧
      ReceiveVote.near r.core.view x.fields.view = true)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view))
    (active : VotePool.blocked r.site.high x = false)
    (available : VotePool.CanAggregate agg (x::xs))
    (a : VoteIngress.Admission) (decode : List UInt8 → Option VotePool.Vote) (encode : VotePool.Vote → List UInt8)
    (gates : a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧ a.stillOpen = true ∧ a.stillAlive = true)
    (frames : ∀ y ∈ x::xs, decode (encode y) = some y ∧ y.fields.instanceId = a.instanceId ∧ peer y ∉ a.own)
    (q : VoteIngress.Queue VotePool.Vote) (every : Nat) (start : q.rows = [])
    (capacity : VotePool.quorum r.config.committee.length ≤ a.cap)
    (room : q.sinceBulk + VotePool.quorum r.config.committee.length < 2^32) :
    let n := VotePool.quorum r.config.committee.length
    ∃ queued ordered qc,
      IngressQuorum.admitBurst decode a q ((x::xs).map fun y => (peer y,encode y)) = some queued ∧
      ordered.Perm (x::xs) ∧ VoteIngress.drain every queued n = ordered.map (IngressQuorum.envelope peer) ∧
      ReceivedQuorum.run r agg raiseStage peer 0 VotePool.empty ordered = some (n,qc) ∧
      qc.fields = x.fields ∧ Certified h (VotePoolAgreement.event x.fields) := by
  obtain ⟨vs,qc,perm,drained,result,same⟩ := IngressQuorum.queuedQuorum r agg raiseStage peer x xs q a.cap every
    fit valid current stage active available start capacity room
  have unchanged := (ReceivedQuorum.stableRun stage agg (fun p s => (p,s)) raiseStage peer vs _ _).trans result
  obtain ⟨_,_,_,_,_,_,exactQC⟩ := ReceivedQuorum.runForms vs (VotePool.emptyCustody _ _) (fun _ _ held => held) unchanged
  rw [members] at exactQC
  have certified := (VotePoolAgreement.certified (authenticated r members uses auth recorded) exactQC).2
  exact ⟨_,vs,qc,IngressQuorum.admittedFrames decode a peer encode q (x::xs) gates frames,
    perm,drained,result,same,same ▸ certified⟩

end Sumeragi.VoteAuthentication
