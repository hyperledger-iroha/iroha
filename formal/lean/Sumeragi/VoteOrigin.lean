import Sumeragi.VoteAuthentication
import Sumeragi.HonestSafety

/-! # Vote signature origin over an actual execution

`VoteAuthentication.Original` attributes every triple the verifier accepts to
an original vote signing. A real verifier accepts every mathematically valid
signature, whether or not it was produced or shown, and signatures over other
signing domains. With `Recorded` and `HonestRules` that premise is then
inconsistent (`original_inconsistent`): an honest key has valid signatures over
two Prepare values of one view.

`HonestOrigin` asks less. `reached` holds of the verification events
`(key, bytes, signature)` a receiver reached in the execution and of the
signatures available to it. Only those events, only vote preimages of the
installed domain, and only uncompromised committee keys need an original
signing occurrence of that preimage, with any signature. Faulty keys may sign
anything. This is honest-key message unforgeability for the signatures that
appeared in one execution, which a secure signature scheme provides. Pool
custody records that every pooled share was reached (`Seen`); a receiver
verifies each share before pooling it.

This is the weakest form found that still gives agreement. The proofs apply
the premise only to the honest members' shares of the certificates they
conclude about, and each application needs exactly what `Recorded` turns into
the history event that `HonestCertified` counts: the key signed that
preimage at some log slot. A different signature on a signed preimage
(malleability) is therefore allowed. Faulty keys, other keys, other domains
and unreached signatures are unconstrained. The reach restriction cannot be
dropped: with every event counted as reached, the premise fails for a
complete verifier (`Witness.not_origin_unrestricted`).

The faulty members' histories are left unconstrained. A certificate is then
known from its honest members (`HonestCertified`), and agreement is stated from
the honest members of two quorums under `HonestMemberRules`
(`honestAgreement`, `commitAgreement`; module `HonestSafety`). Choosing the
faulty histories existentially says the same of one certificate
(`honestCertified_iff`). The agreement proof makes one choice for every
certificate at once (`HonestSafety.pad`: every faulty member has every event)
and reuses `Sumeragi.agreement`.

`Witness` is an execution with a complete verifier and an equivocating faulty
key in which `Original` fails and no recorded log satisfies it, `HonestOrigin`
holds, and two received CommitQCs agree (`Witness.separates`). -/
namespace Sumeragi.VoteOrigin

open VoteAuthentication (Backend Log Recorded project verify domain)
open VotePool (Vote Custody)
open VotePoolAgreement (Domain event)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Premise -/

/-- Verification events reached by a receiver and signatures available to it,
as committee key, signed bytes and signature. -/
abbrev Reached := Nat → List UInt8 → Nat → Prop

/-- An accepted, reached signature of an uncompromised committee key over a
vote preimage of this domain has an original signing occurrence of that
preimage by that key, under any signature. -/
def HonestOrigin (c : Committee) (d : Domain) (backend : Backend) (log : Log) (reached : Reached) : Prop :=
  ∀ key f sig, key ∈ c.members → c.Honest key → d.matches (project f) →
    reached key (VotePreimage.encode f) sig → backend key (VotePreimage.encode f) sig = true →
    ∃ t signed, log key t = some (f,signed)

/-- The idealised premise implies the new one for every set of reached events. -/
theorem honestOrigin_of_original {backend : Backend} {log : Log} (reached : Reached)
    (original : VoteAuthentication.Original backend log) : HonestOrigin c d backend log reached := by
  intro key f sig _ _ _ _ ok
  obtain ⟨t,o,signed,bytes⟩ := original _ _ _ ok
  obtain rfl := VotePreimage.encode_eq_iff.mp bytes
  exact ⟨t,sig,signed⟩

/-- `f` as a Prepare whose block hash bytes all equal `b`. -/
def prepareWith (f : VotePreimage.Fields) (b : UInt8) : VotePreimage.Fields :=
  {f with kind := .prepare, blockHash := Vector.replicate 32 b}

/-- Recorded original signings of two Prepare values in one view by an honest
key contradict `HonestRules`. -/
theorem prepares_inconsistent {log : Log} (rules : HonestRules h) {key : Nat} (honest : c.Honest key)
    (recorded : Recorded h d log) {f : VotePreimage.Fields} (inDomain : d.matches (project f))
    (signedAt : ∀ b : UInt8, ∃ t sig, log key t = some (prepareWith f b,sig)) : False := by
  have prepared (b : UInt8) : ∃ t, h.events key t = event (project (prepareWith f b)) := by
    obtain ⟨t,sig,signed⟩ := signedAt b
    exact ⟨t,recorded key t _ sig signed ⟨inDomain.1,inDomain.2.1,inDomain.2.2⟩⟩
  obtain ⟨i,hi⟩ := prepared 0
  obtain ⟨j,hj⟩ := prepared 1
  have hb : VoteAuthentication.byteIdentity (Vector.replicate 32 (0 : UInt8)).toList =
      VoteAuthentication.byteIdentity (Vector.replicate 32 (1 : UInt8)).toList :=
    congrArg Value.blockHash (Signer.prepareUnique (rules.signing key honest) hi hj)
  exact absurd (VoteAuthentication.byteIdentity_injective hb) (by decide)

/-- A verifier accepting some signature on every message makes the idealised
premise inconsistent with `Recorded` and `HonestRules` at any representable
domain with an honest committee key. -/
theorem original_inconsistent {backend : Backend} {log : Log}
    (complete : ∀ key bytes, ∃ sig, backend key bytes sig = true)
    {key : Nat} (honest : c.Honest key) (f : VotePreimage.Fields) (inDomain : d.matches (project f))
    (original : VoteAuthentication.Original backend log) (recorded : Recorded h d log)
    (rules : HonestRules h) : False :=
  prepares_inconsistent rules honest recorded inDomain fun b => by
    obtain ⟨sig,ok⟩ := complete key (VotePreimage.encode (prepareWith f b))
    obtain ⟨t,o,signed,bytes⟩ := original _ _ _ ok
    rw [VotePreimage.encode_eq_iff.mp bytes] at signed
    exact ⟨t,sig,signed⟩

/-! ## Certificates known from their honest members

`HonestCertified` and `honestAgreement` are in `HonestSafety`. -/

private theorem lower {h' : History c} {e : Event} (same : ∀ p, c.Honest p → h'.events p = h.events p)
    (cert : Certified h' e) : HonestCertified h e := by
  obtain ⟨Q,signed⟩ := cert
  refine ⟨Q,fun p m honest => ?_⟩
  obtain ⟨t,ht⟩ := signed p m
  exact ⟨t,by rw [← same p honest]; exact ht⟩

/-- An honest-member certificate is exactly a certificate for some choice of
the faulty members' histories. -/
theorem honestCertified_iff {e : Event} :
    HonestCertified h e ↔ ∃ h' : History c, (∀ p, c.Honest p → h'.events p = h.events p) ∧ Certified h' e := by
  constructor
  · intro cert
    exact ⟨pad h,fun _ honest => pad_honest honest,certified_pad_iff.mpr cert⟩
  · rintro ⟨h',same,cert⟩
    exact lower same cert

/-! ## Receiver -/

/-- The receiver's verification event for this vote, at its committee key and
concrete signing bytes, was reached, or the signature was available to it. -/
def Seen (reached : Reached) (r : ReceivedQuorum.Receiver) (v : Vote) : Prop :=
  ∀ key f, r.config.committee[v.signer]? = some key → project f = v.fields →
    reached key (VotePreimage.encode f) v.sig

/-- Each valid share is in the domain and has a committee key. An honest key
has the share's event in its history. -/
def HonestAuthenticated (h : History c) (d : Domain) (valid : Vote → Prop) : Prop :=
  ∀ v, valid v → d.matches v.fields ∧ ∃ key, c.members[v.signer]? = some key ∧
    (c.Honest key → ∃ t, h.events key t = event v.fields)

theorem HonestAuthenticated.of_authenticated {valid : Vote → Prop}
    (auth : VotePoolAgreement.Authenticated h d valid) : HonestAuthenticated h d valid := by
  intro v good
  obtain ⟨dom,key,slot,signed⟩ := auth v good
  exact ⟨dom,key,slot,fun _ => signed⟩

/-- An accepted verifier result comes from concrete signing fields. -/
theorem verify_some {backend : Backend} {key : Nat} {v : VotePool.Fields} {sig : Nat}
    (ok : verify backend key v sig = true) :
    ∃ f, project f = v ∧ backend key (VotePreimage.encode f) sig = true := by
  unfold verify at ok
  change Option.any (fun fields => backend key (VotePreimage.encode fields) sig)
    (@dite _ (∃ f, project f = v) (Classical.propDecidable _) (fun h => some h.choose) (fun _ => none)) = true at ok
  split at ok
  · rename_i h
    exact ⟨h.choose,h.choose_spec,by simpa using ok⟩
  · simp at ok

/-- Shares the receiver
verified and reached are attributed for honest keys. -/
theorem authenticated {backend : Backend} {log : Log} {reached : Reached}
    (r : ReceivedQuorum.Receiver) (members : r.config.committee = c.members)
    (uses : r.config.verify = verify backend) (origin : HonestOrigin c (domain r) backend log reached)
    (recorded : Recorded h (domain r) log) :
    HonestAuthenticated h (domain r) (fun v => r.authentic v ∧ Seen reached r v) := by
  intro vote ⟨valid,seen⟩
  obtain ⟨height,instanceId,epoch,key,slot,accepted⟩ := valid
  rw [uses] at accepted
  obtain ⟨f,same,ok⟩ := verify_some accepted
  have group : (domain r).matches (project f) := by
    rw [same]
    exact ⟨instanceId,epoch,height⟩
  refine ⟨same ▸ group,key,members ▸ slot,fun honest => ?_⟩
  have member : key ∈ c.members := by
    rw [← members]
    exact List.mem_of_getElem? slot
  obtain ⟨t,sig,signed⟩ := origin key f vote.sig member honest group (seen key f slot same) ok
  exact ⟨t,by rw [← same]; exact recorded key t f sig signed group⟩

theorem exactRefine {n : Nat} {p : VotePool.Pool} {valid valid' : Vote → Prop} {agg x qc}
    (formed : VotePool.Exact n p valid agg x qc)
    (narrow : ∀ i v, p x.fields.kind x.fields.view i = some v → valid v → v.fields = qc.fields → valid' v) :
    VotePool.Exact n p valid' agg x qc := by
  dsimp only [VotePool.Exact] at formed ⊢
  obtain ⟨size,unique,signers,aggs,covered⟩ := formed
  refine ⟨size,unique,signers,aggs,fun i m => ?_⟩
  obtain ⟨v,inVs,slot,good,idx,bound,same,rest⟩ := covered i m
  exact ⟨v,inVs,slot,narrow i v slot good same,idx,bound,same,rest⟩

/-- `VotePoolAgreement.certified` for honest members: the exact signer bitmap
yields an honest-member certificate. -/
theorem certified {valid : Vote → Prop} {p agg x qc} (auth : HonestAuthenticated h d valid)
    (formed : VotePool.Exact c.members.length p valid agg x qc) :
    d.matches qc.fields ∧ HonestCertified h (event qc.fields) := by
  have lifted : VotePoolAgreement.Authenticated (pad h) d valid := by
    intro v good
    obtain ⟨dom,key,slot,signed⟩ := auth v good
    refine ⟨dom,key,slot,?_⟩
    cases hf : c.faulty key with
    | true => exact pad_faulty hf _
    | false =>
      obtain ⟨t,ht⟩ := signed hf
      exact ⟨t,by rw [pad_honest hf]; exact ht⟩
  obtain ⟨dom,cert⟩ := VotePoolAgreement.certified lifted formed
  exact ⟨dom,certified_pad_iff.mp cert⟩

theorem custodyAnd {n : Nat} {p : VotePool.Pool} {a b : Vote → Prop}
    (left : Custody n p a) (right : Custody n p b) : Custody n p (fun v => a v ∧ b v) := by
  intro k w i v held
  obtain ⟨kind,view,idx,bound,ok⟩ := left k w i v held
  exact ⟨kind,view,idx,bound,ok,(right k w i v held).2.2.2.2⟩

theorem custodyLeft {n : Nat} {p : VotePool.Pool} {a b : Vote → Prop}
    (both : Custody n p (fun v => a v ∧ b v)) : Custody n p a := by
  intro k w i v held
  obtain ⟨kind,view,idx,bound,ok,_⟩ := both k w i v held
  exact ⟨kind,view,idx,bound,ok⟩

theorem custodyRight {n : Nat} {p : VotePool.Pool} {a b : Vote → Prop}
    (both : Custody n p (fun v => a v ∧ b v)) : Custody n p b := by
  intro k w i v held
  obtain ⟨kind,view,idx,bound,_,ok⟩ := both k w i v held
  exact ⟨kind,view,idx,bound,ok⟩

/-- Any custodied pool is within the events when every event counts as reached. -/
theorem seenAll {n : Nat} {p : VotePool.Pool} {valid : Vote → Prop} (r : ReceivedQuorum.Receiver)
    (held : Custody n p valid) : Custody n p (Seen (fun _ _ _ => True) r) := by
  intro k w i v slot
  obtain ⟨kind,view,idx,bound,_⟩ := held k w i v slot
  exact ⟨kind,view,idx,bound,fun _ _ _ _ => trivial⟩

/-- A receiver step keeps a second custody predicate when the stepped vote
satisfies it and stage reentry keeps it on authentic pools. -/
theorem stepSeen {r : ReceivedQuorum.Receiver} {agg raise p peer x} {seen : Vote → Prop}
    (held : Custody r.config.committee.length p r.authentic)
    (seenHeld : Custody r.config.committee.length p seen) (arrival : seen x)
    (raised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (seenRaised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length p seen → Custody r.config.committee.length (raise p s).1 seen) :
    Custody r.config.committee.length (ReceivedQuorum.step r agg raise p peer x).1
      (fun v => r.authentic v ∧ seen v) := by
  have both := custodyAnd held seenHeld
  have again : ∀ p s, Custody r.config.committee.length p (fun v => r.authentic v ∧ seen v) →
      Custody r.config.committee.length (raise p s).1 (fun v => r.authentic v ∧ seen v) :=
    fun p s kept => custodyAnd (raised p s (custodyLeft kept))
      (seenRaised p s (custodyLeft kept) (custodyRight kept))
  unfold ReceivedQuorum.step
  split
  · cases decision : (ReceiveVote.receive r.config {r.core with votes := p} peer x).decision <;>
      simp only [decision] <;> try exact both
    obtain ⟨rfl,height,_,_,_,auth⟩ := (ReceiveVote.pooled_iff ..).mp decision
    exact VotePool.insertCustody both ⟨⟨height,auth⟩,arrival⟩ again
  · exact both

/-! ## Formation -/

/-- One published packet and the local certificate actually returned when its
remote occurrence was serviced. The cryptographic premise is
`origin` over the reached events. `seenHeld`, `seenReentry` and `arrival` keep
the pool within those events. -/
structure Formation {c : Committee} (h : History c) (d : Domain) where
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
  reached : Reached
  origin : HonestOrigin c d backend log reached
  recorded : Recorded h d log
  pool : VotePool.Pool
  agg : VotePool.Aggregate
  raiseStage : ReceivedQuorum.Raise
  held : Custody c.members.length pool (nodes dest).core.authentic
  reentry : ∀ p s, Custody c.members.length p (nodes dest).core.authentic →
    Custody c.members.length (raiseStage p s).1 (nodes dest).core.authentic
  seenHeld : Custody c.members.length pool (Seen reached (nodes dest).core)
  seenReentry : ∀ p s, Custody c.members.length p (nodes dest).core.authentic →
    Custody c.members.length p (Seen reached (nodes dest).core) →
    Custody c.members.length (raiseStage p s).1 (Seen reached (nodes dest).core)
  arrival : Seen reached (nodes dest).core vote
  qc : VotePool.QC
  formed : let q := VoteExchange.queued (nodes dest) sender vote
    VoteExchange.certificateAt (nodes dest).core agg raiseStage pool
      (VoteIngress.drain (nodes dest).every q q.rows.length) turn = some qc

/-- A formed certificate is in the domain and known from its honest members. -/
theorem Formation.certified (f : Formation h d) :
    f.qc.fields = f.vote.fields ∧ d.matches f.vote.fields ∧ HonestCertified h (event f.vote.fields) := by
  have yes : (ReceivedQuorum.step (f.nodes f.dest).core f.agg f.raiseStage f.pool f.sender f.vote).2 = some f.qc := by
    simpa only [VoteExchange.certificateAt,f.path.serviced,Option.bind_some,VoteIngress.Envelope] using f.formed
  have held : Custody (f.nodes f.dest).core.config.committee.length f.pool (f.nodes f.dest).core.authentic := by
    simpa only [f.members] using f.held
  have reentry : ∀ p s, Custody (f.nodes f.dest).core.config.committee.length p (f.nodes f.dest).core.authentic →
      Custody (f.nodes f.dest).core.config.committee.length (f.raiseStage p s).1 (f.nodes f.dest).core.authentic := by
    simpa only [f.members] using f.reentry
  obtain ⟨_,_,_,_,_,same,exactQC⟩ := ReceivedQuorum.formed held reentry yes
  have seen := stepSeen (agg := f.agg) (peer := f.sender) (x := f.vote)
    (seen := Seen f.reached (f.nodes f.dest).core) held (by simpa only [f.members] using f.seenHeld)
    f.arrival reentry (by simpa only [f.members] using f.seenReentry)
  rw [f.members] at exactQC seen
  have both := exactRefine
    (valid' := fun v => (f.nodes f.dest).core.authentic v ∧ Seen f.reached (f.nodes f.dest).core v) exactQC
    (fun i v slot _ _ => (seen _ _ _ _ slot).2.2.2.2)
  have origin : HonestOrigin c (domain (f.nodes f.dest).core) f.backend f.log f.reached := by
    rw [f.installed]; exact f.origin
  have recorded : Recorded h (domain (f.nodes f.dest).core) f.log := by
    rw [f.installed]; exact f.recorded
  have auth := VoteOrigin.authenticated (f.nodes f.dest).core f.members f.usesBackend origin recorded
  rw [f.installed] at auth
  obtain ⟨dom,cert⟩ := VoteOrigin.certified auth both
  rw [same] at dom cert
  exact ⟨same,dom,cert⟩

/-- Two received
CommitQCs at the same instance, epoch and height agree across views. -/
theorem commitAgreement (rules : HonestMemberRules h) (a b : Formation h d)
    (left : a.qc.fields.kind = .commit) (right : b.qc.fields.kind = .commit) :
    a.qc.fields.value = b.qc.fields.value := by
  obtain ⟨af,_,ac⟩ := a.certified
  obtain ⟨bf,_,bc⟩ := b.certified
  rw [← af] at ac
  rw [← bf] at bc
  have ac' : HonestCertified h (.commit a.qc.fields.view.toNat a.qc.fields.value) := by
    simpa [VotePoolAgreement.event,left] using ac
  have bc' : HonestCertified h (.commit b.qc.fields.view.toNat b.qc.fields.value) := by
    simpa [VotePoolAgreement.event,right] using bc
  exact honestAgreement rules ac' bc'

/-- The agreement conclusion at the Rust byte-array boundary. -/
theorem commitBytes (rules : HonestMemberRules h) (a b : Formation h d) {left right : VotePreimage.Fields}
    (leftQC : a.qc.fields = project left) (rightQC : b.qc.fields = project right)
    (lc : left.kind = .commit) (rc : right.kind = .commit) :
    left.blockHash = right.blockHash ∧ left.result = right.result := by
  have agree := commitAgreement rules a b (by simpa [leftQC,project] using lc) (by simpa [rightQC,project] using rc)
  rw [leftQC,rightQC] at agree
  obtain ⟨block,result⟩ := Value.mk.inj agree
  exact ⟨Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective block),
    Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective result)⟩

/-! ## Quiet burst -/

/-- `ReceivedQuorum.runForms` with a second custody predicate held by every
serviced vote. -/
theorem runFormsSeen {r : ReceivedQuorum.Receiver} {agg raise peer handled p k qc} {seen : Vote → Prop}
    (xs : List Vote)
    (raised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (seenRaised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length p seen → Custody r.config.committee.length (raise p s).1 seen)
    (held : Custody r.config.committee.length p r.authentic)
    (seenHeld : Custody r.config.committee.length p seen)
    (arrivals : ∀ y ∈ xs, seen y)
    (result : ReceivedQuorum.run r agg raise peer handled p xs = some (k,qc)) :
    ∃ i x after, xs[i]? = some x ∧ k = handled+i+1 ∧ qc.fields = x.fields ∧
      VotePool.Exact r.config.committee.length after (fun v => r.authentic v ∧ seen v) agg x qc := by
  induction xs generalizing p handled with
  | nil => contradiction
  | cons x rest ih =>
    have kept := stepSeen (agg := agg) (peer := peer x) held seenHeld (arrivals x (by simp)) raised seenRaised
    cases one : ReceivedQuorum.step r agg raise p (peer x) x with
    | mk after certificate =>
      rw [one] at kept
      cases certificate with
      | none =>
        obtain ⟨i,v,last,atVote,count,same,exactQC⟩ :=
          ih (custodyLeft kept) (custodyRight kept) (fun y m => arrivals y (by simp [m]))
            (by simpa [ReceivedQuorum.run,one] using result)
        exact ⟨i+1,v,last,atVote,by omega,same,exactQC⟩
      | some out =>
        simp only [ReceivedQuorum.run,one,Option.some.injEq,Prod.mk.injEq] at result
        obtain ⟨rfl,rfl⟩ := result
        obtain ⟨_,_,_,_,_,same,exactQC⟩ :=
          ReceivedQuorum.formed held raised (show (ReceivedQuorum.step r agg raise p (peer x) x).2 = some out by simp [one])
        rw [one] at exactQC
        exact ⟨0,x,_,rfl,rfl,same,exactRefine exactQC (fun i v slot _ _ => (kept _ _ _ _ slot).2.2.2.2)⟩

/-- From a burst of actual incoming frame bytes to the protocol certificate.
Every vote of the
burst was reached by this receiver. -/
theorem burstCertificate (r : ReceivedQuorum.Receiver)
    (members : r.config.committee = c.members) {backend : Backend} {log : Log} {reached : Reached}
    (uses : r.config.verify = verify backend)
    (origin : HonestOrigin c (domain r) backend log reached) (recorded : Recorded h (domain r) log)
    (agg : VotePool.Aggregate) (raiseStage : ReceivedQuorum.Raise)
    (peer : Vote → Nat) (x : Vote) (xs : List Vote)
    (fit : VotePool.Fits r.config.committee.length (x::xs) x.fields)
    (valid : ∀ y ∈ x::xs, ReceiveVote.Valid r.config y)
    (arrivals : ∀ y ∈ x::xs, Seen reached r y)
    (current : r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧ r.awaiting = false ∧
      ReceiveVote.near r.core.view x.fields.view = true)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view))
    (active : VotePool.blocked r.site.high x = false)
    (available : VotePool.CanAggregate agg (x::xs))
    (a : VoteIngress.Admission) (decode : List UInt8 → Option Vote) (encode : Vote → List UInt8)
    (gates : a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧ a.stillOpen = true ∧ a.stillAlive = true)
    (frames : ∀ y ∈ x::xs, decode (encode y) = some y ∧ y.fields.instanceId = a.instanceId ∧ peer y ∉ a.own)
    (q : VoteIngress.Queue Vote) (every : Nat) (start : q.rows = [])
    (capacity : VotePool.quorum r.config.committee.length ≤ a.cap) :
    let n := VotePool.quorum r.config.committee.length
    ∃ queued ordered qc,
      IngressQuorum.admitBurst decode a q ((x::xs).map fun y => (peer y,encode y)) = some queued ∧
      ordered.Perm (x::xs) ∧ VoteIngress.drain every queued n = ordered.map (IngressQuorum.envelope peer) ∧
      ReceivedQuorum.run r agg raiseStage peer 0 VotePool.empty ordered = some (n,qc) ∧
      qc.fields = x.fields ∧ HonestCertified h (event x.fields) := by
  obtain ⟨vs,qc,perm,drained,result,same⟩ := IngressQuorum.queuedQuorum r agg raiseStage peer x xs q a.cap every
    fit valid current stage active available start capacity
  have unchanged := (ReceivedQuorum.stableRun stage agg (fun p s => (p,s)) raiseStage peer vs _ _).trans result
  obtain ⟨_,_,_,_,_,_,exactQC⟩ := runFormsSeen (seen := Seen reached r) (raise := fun p s => (p,s)) vs
    (fun _ _ held => held)
    (fun _ _ _ held => held) (VotePool.emptyCustody _ _) (VotePool.emptyCustody _ _)
    (fun y m => arrivals y (perm.mem_iff.mp m)) unchanged
  rw [members] at exactQC
  have cert := (VoteOrigin.certified (VoteOrigin.authenticated r members uses origin recorded) exactQC).2
  exact ⟨_,vs,qc,IngressQuorum.admittedFrames decode a peer encode q (x::xs) gates frames,
    perm,drained,result,same,same ▸ cert⟩

/-! ## Witness

Four keys, key 3 faulty, one installed domain at height 9 and view 0. The
backend accepts every valid signature on every byte string. It accepts honest
key 0's signature on Commit Y, which key 0 never released, and faulty key 3
signs both Commit X and Commit Y. Two receivers complete CommitQCs: the first
pools key 3's Commit Y share, the second uses key 3's Commit X share. -/
namespace Witness
open VoteExchange VoteIngress VotePool

/-- Commit X at height 9 and view 0. -/
def fx : VotePreimage.Fields :=
  ⟨.commit, Vector.replicate 32 1, 7, Vector.replicate 32 2, 9, 0, Vector.replicate 32 3, Vector.replicate 32 4⟩
/-- Commit Y in the same domain and view. -/
def fy : VotePreimage.Fields := {fx with blockHash := Vector.replicate 32 5}

def X : Value := (project fx).value
def Y : Value := (project fy).value

theorem fx_ne_fy : fx ≠ fy := fun same =>
  absurd (congrArg VotePreimage.Fields.blockHash same) (by decide)

theorem x_ne_y : X ≠ Y := by decide

/-- Four keys; key 3 is faulty. -/
def committee : Committee := ⟨[0,1,2,3], by decide, by decide, fun k => k == 3, by decide⟩

/-- The unique valid signature of a key on a byte string. -/
def sign (key : Nat) (bytes : List UInt8) : Nat := VoteAuthentication.byteIdentity bytes * 4 + key

/-- Accepts every valid signature on every byte string, released or not. -/
def backend : Backend := fun key bytes sig => sig == sign key bytes

theorem complete : ∀ key bytes, ∃ sig, backend key bytes sig = true :=
  fun key bytes => ⟨sign key bytes, by simp [backend]⟩

/-- Honest keys prepare X, learn its PrepareQC and commit X. -/
def honestEvent : Nat → Event
  | 0 => .prepare 0 X
  | 1 => .learn 0 X
  | 2 => .commit 0 X
  | _ => .idle

/-- Faulty key 3 signs Commit X and Commit Y in the same view. -/
def faultyEvent : Nat → Event
  | 0 => .commit 0 X
  | 1 => .commit 0 Y
  | _ => .idle

def history : History committee := ⟨fun p t => if p = 3 then faultyEvent t else honestEvent t⟩

/-- Original signings. Honest keys signed only Commit X at slot 2. -/
def log (key t : Nat) : Option (VotePreimage.Fields × Nat) :=
  if key = 3 then
    (if t = 0 then some (fx, sign 3 (VotePreimage.encode fx))
     else if t = 1 then some (fy, sign 3 (VotePreimage.encode fy)) else none)
  else if key < 3 ∧ t = 2 then some (fx, sign key (VotePreimage.encode fx)) else none

/-- The verification events of this execution: each key's share of Commit X
and faulty key 3's share of Commit Y, with their valid signatures. -/
def reached : Reached := fun key bytes sig =>
  sig = sign key bytes ∧ (bytes = VotePreimage.encode fx ∨ key = 3 ∧ bytes = VotePreimage.encode fy)

noncomputable def receiver : ReceivedQuorum.Receiver where
  config := ⟨(project fx).instanceId, (project fx).epoch, committee.members, verify backend⟩
  core := ⟨9, 0, empty, none, fun _ => 0, none, fun _ _ => false, fun _ => false⟩
  stage := 2
  tip := 8
  halted := false
  awaiting := false

theorem honest_ne {p : Nat} (honest : committee.Honest p) : p ≠ 3 := by
  rintro rfl
  exact absurd (show committee.faulty 3 = false from honest) (by decide)

theorem history_honest {p : Nat} (hp : p ≠ 3) : history.events p = honestEvent :=
  funext fun _ => if_neg hp

theorem history_faulty : history.events 3 = faultyEvent :=
  funext fun t => show (if (3 : Nat) = 3 then faultyEvent t else honestEvent t) = faultyEvent t from if_pos rfl

theorem follows : Signer.Follows honestEvent := by
  intro t
  match t with
  | 0 => exact (show (0 : Nat) ≤ 0 ∧ (0 : Nat) ≤ 0 from ⟨Nat.le_refl 0, Nat.le_refl 0⟩)
  | 1 => exact trivial
  | 2 => exact (show (0 : Nat) ≤ 0 ∧ (some (0,X) : Option (Nat × Value)) = some (0,X) from ⟨Nat.le_refl 0, rfl⟩)
  | _+3 => exact trivial

def honestQuorum : Quorum committee := ⟨fun k => k != 3, by decide⟩

theorem honestQuorum_ne {p : Nat} (m : p ∈ honestQuorum) : p ≠ 3 := by
  rintro rfl
  exact absurd m.2 (by decide)

theorem prepared : PrepareQC history 0 X :=
  ⟨honestQuorum, fun p m => ⟨0, by rw [history_honest (honestQuorum_ne m)]; rfl⟩⟩

theorem rules : HonestRules history where
  signing p honest := by
    rw [history_honest (honest_ne honest)]
    exact follows
  learned p honest t v x ev := by
    rw [history_honest (honest_ne honest)] at ev
    match t, ev with
    | 0, ev => cases ev
    | 1, ev =>
      obtain ⟨rfl,rfl⟩ := Event.learn.inj ev
      exact prepared
    | 2, ev => cases ev
    | _+3, ev => cases ev
  justified p honest t w x ev := by
    rw [history_honest (honest_ne honest)] at ev
    match t, ev with
    | 0, ev => exact absurd (Event.prepare.inj ev).1 (by omega)
    | 1, ev => cases ev
    | 2, ev => cases ev
    | _+3, ev => cases ev

theorem recorded : Recorded history (domain receiver) log := by
  intro key t f sig logged _
  unfold log at logged
  by_cases k : key = 3
  · subst k
    rw [if_pos rfl] at logged
    rw [history_faulty]
    split at logged
    · subst_vars
      cases logged
      rfl
    · split at logged
      · subst_vars
        cases logged
        rfl
      · cases logged
  · rw [if_neg k] at logged
    rw [history_honest k]
    split at logged
    · rename_i at2
      obtain ⟨_,rfl⟩ := at2
      cases logged
      rfl
    · cases logged

theorem log_honest {key t : Nat} {f : VotePreimage.Fields} {sig : Nat} (k : key ≠ 3)
    (logged : log key t = some (f,sig)) : f = fx := by
  unfold log at logged
  rw [if_neg k] at logged
  split at logged
  · exact (congrArg Prod.fst (Option.some.inj logged)).symm
  · cases logged

/-- The new premise holds for this backend, log and execution. -/
theorem origin : HonestOrigin committee (domain receiver) backend log reached := by
  intro key f sig member honest _ seen _
  have k := honest_ne honest
  have small : key < 3 := by
    simp only [committee,List.mem_cons,List.mem_nil_iff,or_false] at member
    omega
  obtain ⟨rfl,which⟩ := seen
  rcases which with same | ⟨three,_⟩
  · obtain rfl := VotePreimage.encode_eq_iff.mp same
    exact ⟨2,sign key (VotePreimage.encode fx),by simp [log,k,small]⟩
  · exact absurd three k

/-- Honest key 0's valid signature on Commit Y is accepted but was never released. -/
theorem unreleased : backend 0 (VotePreimage.encode fy) (sign 0 (VotePreimage.encode fy)) = true ∧
    ∀ t sig, log 0 t ≠ some (fy,sig) :=
  ⟨by simp [backend],fun _ _ logged => fx_ne_fy (log_honest (by decide) logged).symm⟩

theorem not_original : ¬ VoteAuthentication.Original backend log := by
  intro original
  obtain ⟨t,o,logged,bytes⟩ := original 0 _ _ unreleased.1
  obtain rfl := VotePreimage.encode_eq_iff.mp bytes
  exact unreleased.2 t _ logged

/-- No log satisfies the idealised premise with this backend and recorded history. -/
theorem no_original_log :
    ¬ ∃ log' : Log, VoteAuthentication.Original backend log' ∧ Recorded history (domain receiver) log' :=
  fun ⟨_,original,records⟩ => original_inconsistent complete (show committee.Honest 0 from rfl) fx
    ⟨rfl,rfl,rfl⟩ original records rules

/-- Counting every event as reached would make the new premise false here. -/
theorem not_origin_unrestricted : ¬ HonestOrigin committee (domain receiver) backend log (fun _ _ _ => True) := by
  intro origin
  obtain ⟨t,sig,logged⟩ := origin 0 fy _ (by simp [committee]) rfl ⟨rfl,rfl,rfl⟩ trivial unreleased.1
  exact unreleased.2 t sig logged

/-! Two receptions, each completing a CommitQC. -/

def share (g : VotePreimage.Fields) (i : Nat) : Vote := ⟨project g, i, sign i (VotePreimage.encode g)⟩

def wire : List UInt8 := [7]

noncomputable def node (x : Vote) : Endpoint where
  decode := fun b => if b == wire then some x else none
  openWire := true
  admission := ⟨true,true,true,true,true,[],(project fx).instanceId,4⟩
  queue := {}
  every := 1
  core := receiver

def dispatch (x : Vote) : Dispatch :=
  ⟨[.send [100] 0], [[]], fun _ _ => {sends := {physical := [(100, wireFrame x wire)]}}, 0, 0⟩

def wireLink : Link := fun _ _ _ _ => some (10, wire)

def keep : ReceivedQuorum.Raise := fun p s => (p,s)
def aggregate : Aggregate := fun sigs => some sigs.length

theorem queued_rows (i : Nat) : (queued (node (share fx i)) 10 (share fx i)).rows = [Envelope 10 (share fx i)] := rfl

theorem served_eq (i : Nat) :
    drain (node (share fx i)).every (queued (node (share fx i)) 10 (share fx i))
      (queued (node (share fx i)) 10 (share fx i)).rows.length = [Envelope 10 (share fx i)] := by
  have perm := drain_perm (queued (node (share fx i)) 10 (share fx i)) (node (share fx i)).every _ rfl
  rw [queued_rows] at perm
  exact List.perm_singleton.mp perm

theorem passage (i : Nat) :
    Passage (dispatch (share fx i)) wireLink (fun _ => node (share fx i)) 100 10 (share fx i) wire 0 where
  called := rfl
  arrived := rfl
  accepted := rfl
  serviced := by
    show (drain (node (share fx i)).every (queued (node (share fx i)) 10 (share fx i))
      (queued (node (share fx i)) 10 (share fx i)).rows.length)[0]? = _
    rw [served_eq]
    rfl
  laneDrained := by
    show ((drain (node (share fx i)).every (queued (node (share fx i)) 10 (share fx i))
      (queued (node (share fx i)) 10 (share fx i)).rows.length).drop 1).filter _ = _
    rw [served_eq]
    rfl

theorem shareValid {g : VotePreimage.Fields} {i : Nat} (slot : committee.members[i]? = some i)
    (inst : (project g).instanceId = receiver.config.instanceId) (ep : (project g).epoch = receiver.config.epoch) :
    ReceiveVote.Valid receiver.config (share g i) := by
  refine ⟨inst,ep,i,slot,?_⟩
  change verify backend i (project g) (sign i (VotePreimage.encode g)) = true
  simp [VoteAuthentication.verify_project,backend]

theorem shareAuthentic {g : VotePreimage.Fields} {i : Nat} (slot : committee.members[i]? = some i)
    (inst : (project g).instanceId = receiver.config.instanceId) (ep : (project g).epoch = receiver.config.epoch)
    (height : (project g).height = receiver.core.height) : receiver.authentic (share g i) :=
  ⟨height,shareValid slot inst ep⟩

theorem shareSeen {g : VotePreimage.Fields} {i : Nat} (slot : committee.members[i]? = some i)
    (ok : reached i (VotePreimage.encode g) (sign i (VotePreimage.encode g))) : Seen reached receiver (share g i) := by
  intro key f found same
  obtain rfl : i = key := Option.some.inj (slot.symm.trans found)
  obtain rfl : f = g := VoteAuthentication.project_injective same
  exact ok

theorem stepAt (p : Pool) (i : Nat) (qc : QC) (slot : committee.members[i]? = some i)
    (free : p .commit 0 i = none)
    (forms : (VotePool.insert 4 aggregate keep receiver.site p (share fx i)).2 = some qc) :
    (ReceivedQuorum.step receiver aggregate keep p 10 (share fx i)).2 = some qc := by
  have cur : VoteIngress.atHeight receiver.round 10 (share fx i).fields.instanceId (share fx i).fields.height =
      .current :=
    (VoteIngress.current_iff _ _ _ _).mpr ⟨rfl,rfl,show (8 : UInt64) < 9 by decide,rfl,rfl⟩
  have dec : (ReceiveVote.receive receiver.config {receiver.core with votes := p} 10 (share fx i)).decision =
      .pool (share fx i) :=
    (ReceiveVote.pooled_iff _ _ _ _).mpr
      ⟨rfl,rfl,rfl,(List.getElem?_eq_some_iff.mp slot).1,free,shareValid slot rfl rfl⟩
  simp only [ReceivedQuorum.step,cur,dec,if_true]
  exact forms

def poolA : Pool := put 4 (put 4 (put 4 empty (share fx 1)) (share fx 2)) (share fy 3)
def qcA : QC := ⟨project fx, [0,1,2], 3⟩
def poolB : Pool := put 4 (put 4 empty (share fx 2)) (share fx 3)
def qcB : QC := ⟨project fx, [1,2,3], 3⟩

theorem formsA : (VotePool.insert 4 aggregate keep receiver.site poolA (share fx 0)).2 = some qcA := by
  decide +kernel

theorem formsB : (VotePool.insert 4 aggregate keep receiver.site poolB (share fx 1)).2 = some qcB := by
  decide +kernel

theorem heldA : Custody 4 poolA receiver.authentic :=
  putCustody (putCustody (putCustody (emptyCustody _ _) (shareAuthentic rfl rfl rfl rfl))
    (shareAuthentic rfl rfl rfl rfl)) (shareAuthentic rfl rfl rfl rfl)

theorem seenA : Custody 4 poolA (Seen reached receiver) :=
  putCustody (putCustody (putCustody (emptyCustody _ _) (shareSeen rfl ⟨rfl,.inl rfl⟩))
    (shareSeen rfl ⟨rfl,.inl rfl⟩)) (shareSeen rfl ⟨rfl,.inr ⟨rfl,rfl⟩⟩)

theorem heldB : Custody 4 poolB receiver.authentic :=
  putCustody (putCustody (emptyCustody _ _) (shareAuthentic rfl rfl rfl rfl)) (shareAuthentic rfl rfl rfl rfl)

theorem seenB : Custody 4 poolB (Seen reached receiver) :=
  putCustody (putCustody (emptyCustody _ _) (shareSeen rfl ⟨rfl,.inl rfl⟩)) (shareSeen rfl ⟨rfl,.inl rfl⟩)

theorem formed (p : Pool) (i : Nat) (qc : QC) (slot : committee.members[i]? = some i)
    (free : p .commit 0 i = none)
    (forms : (VotePool.insert 4 aggregate keep receiver.site p (share fx i)).2 = some qc) :
    let q := queued (node (share fx i)) 10 (share fx i)
    certificateAt (node (share fx i)).core aggregate keep p (drain (node (share fx i)).every q q.rows.length) 0 =
      some qc := by
  show certificateAt receiver aggregate keep p (drain (node (share fx i)).every
    (queued (node (share fx i)) 10 (share fx i)) (queued (node (share fx i)) 10 (share fx i)).rows.length) 0 = _
  rw [served_eq]
  exact stepAt p i qc slot free forms

/-- Receiver of key 0's share: shares of keys 1 and 2 for X and faulty key
3's share for Y are pooled. -/
noncomputable def first : Formation history (domain receiver) where
  tx := dispatch (share fx 0)
  link := wireLink
  nodes := fun _ => node (share fx 0)
  dest := 100
  sender := 10
  vote := share fx 0
  bytes := wire
  turn := 0
  path := passage 0
  members := rfl
  installed := rfl
  backend := backend
  log := log
  usesBackend := rfl
  reached := reached
  origin := origin
  recorded := recorded
  pool := poolA
  agg := aggregate
  raiseStage := keep
  held := heldA
  reentry := fun _ _ held => held
  seenHeld := seenA
  seenReentry := fun _ _ _ held => held
  arrival := shareSeen rfl ⟨rfl,.inl rfl⟩
  qc := qcA
  formed := formed poolA 0 qcA rfl rfl formsA

/-- Receiver of key 1's share: shares of key 2 and faulty key 3 for X are pooled. -/
noncomputable def second : Formation history (domain receiver) where
  tx := dispatch (share fx 1)
  link := wireLink
  nodes := fun _ => node (share fx 1)
  dest := 100
  sender := 10
  vote := share fx 1
  bytes := wire
  turn := 0
  path := passage 1
  members := rfl
  installed := rfl
  backend := backend
  log := log
  usesBackend := rfl
  reached := reached
  origin := origin
  recorded := recorded
  pool := poolB
  agg := aggregate
  raiseStage := keep
  held := heldB
  reentry := fun _ _ held => held
  seenHeld := seenB
  seenReentry := fun _ _ _ held => held
  arrival := shareSeen rfl ⟨rfl,.inl rfl⟩
  qc := qcB
  formed := formed poolB 1 qcB rfl rfl formsB

theorem agrees : first.qc.fields.value = second.qc.fields.value :=
  commitAgreement rules.honestMember first second rfl rfl

/-- The separating instance. The verifier accepts honest key 0's unreleased
signature on Commit Y; faulty key 3 signs both values, its Commit Y share is
pooled by the first receiver and its Commit X share completes the second
CommitQC. The idealised premise fails for this log and for every recorded
log, the new premise holds, and the two received CommitQCs agree. -/
theorem separates :
    backend 0 (VotePreimage.encode fy) (sign 0 (VotePreimage.encode fy)) = true ∧
    (∀ t sig, log 0 t ≠ some (fy,sig)) ∧
    history.events 3 0 = .commit 0 X ∧ history.events 3 1 = .commit 0 Y ∧ X ≠ Y ∧
    first.pool .commit 0 3 = some (share fy 3) ∧ second.qc.signers = [1,2,3] ∧
    ¬ VoteAuthentication.Original backend log ∧
    (¬ ∃ log' : Log, VoteAuthentication.Original backend log' ∧ Recorded history (domain receiver) log') ∧
    HonestOrigin committee (domain receiver) backend log reached ∧ HonestRules history ∧
    first.qc.fields.value = second.qc.fields.value :=
  ⟨unreleased.1,unreleased.2,rfl,rfl,x_ne_y,rfl,rfl,not_original,no_original_log,origin,rules,agrees⟩

end Witness

end Sumeragi.VoteOrigin
