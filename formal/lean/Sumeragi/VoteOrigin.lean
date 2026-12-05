import Sumeragi.VoteAuthentication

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
signing occurrence. Faulty keys may sign anything. This is honest-key
unforgeability for the signatures that appeared in one execution, which a
secure signature scheme provides. Pool custody records that every
certificate share was reached (`Seen`).

The faulty members' histories are left unconstrained. A certificate is then
known from its honest members (`HonestCertified`), and agreement is stated from
the honest members of two quorums (`agreement`). Choosing the faulty histories
existentially says the same of one certificate (`honestCertified_iff`). The
proof of `agreement` makes that choice for both certificates at once
(`extend`) and reuses `Sumeragi.agreement`. -/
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
vote preimage of this domain has an original signing occurrence. -/
def HonestOrigin (c : Committee) (d : Domain) (backend : Backend) (log : Log) (reached : Reached) : Prop :=
  ∀ key f sig, key ∈ c.members → c.Honest key → d.matches (project f) →
    reached key (VotePreimage.encode f) sig → backend key (VotePreimage.encode f) sig = true →
    ∃ t, log key t = some (f,sig)

/-- The idealised premise implies the new one for every set of reached events. -/
theorem honestOrigin_of_original {backend : Backend} {log : Log} (reached : Reached)
    (original : VoteAuthentication.Original backend log) : HonestOrigin c d backend log reached := by
  intro key f sig _ _ _ _ ok
  obtain ⟨t,o,signed,bytes⟩ := original _ _ _ ok
  obtain rfl := VotePreimage.encode_eq_iff.mp bytes
  exact ⟨t,signed⟩

private def prepareWith (f : VotePreimage.Fields) (b : UInt8) : VotePreimage.Fields :=
  {f with kind := .prepare, blockHash := Vector.replicate 32 b}

/-- A verifier accepting some signature on every message makes the idealised
premise inconsistent with `Recorded` and `HonestRules` at any representable
domain with an honest committee key. -/
theorem original_inconsistent {backend : Backend} {log : Log}
    (complete : ∀ key bytes, ∃ sig, backend key bytes sig = true)
    {key : Nat} (honest : c.Honest key) (f : VotePreimage.Fields) (inDomain : d.matches (project f))
    (original : VoteAuthentication.Original backend log) (recorded : Recorded h d log)
    (rules : HonestRules h) : False := by
  have prepared (b : UInt8) : ∃ t, h.events key t =
      .prepare f.view.toNat ⟨VoteAuthentication.byteIdentity (Vector.replicate 32 b).toList,
        VoteAuthentication.byteIdentity f.result.toList⟩ := by
    let g := prepareWith f b
    have domainG : d.matches (project g) := ⟨inDomain.1,inDomain.2.1,inDomain.2.2⟩
    obtain ⟨sig,ok⟩ := complete key (VotePreimage.encode g)
    obtain ⟨t,o,signed,bytes⟩ := original _ _ _ ok
    have same : o = g := VotePreimage.encode_eq_iff.mp bytes
    rw [same] at signed
    exact ⟨t,recorded key t g sig signed domainG⟩
  obtain ⟨i,hi⟩ := prepared 0
  obtain ⟨j,hj⟩ := prepared 1
  have hb : VoteAuthentication.byteIdentity (Vector.replicate 32 (0 : UInt8)).toList =
      VoteAuthentication.byteIdentity (Vector.replicate 32 (1 : UInt8)).toList :=
    congrArg Value.blockHash (Signer.prepareUnique (rules.signing key honest) hi hj)
  exact absurd (VoteAuthentication.byteIdentity_injective hb) (by decide)

/-! ## Certificates known from their honest members -/

/-- Every honest member of one exact quorum has the event in its history. -/
def HonestCertified (h : History c) (e : Event) : Prop :=
  ∃ Q : Quorum c, ∀ p ∈ Q, c.Honest p → ∃ t, h.events p t = e

theorem HonestCertified.of_certified {e : Event} (cert : Certified h e) : HonestCertified h e := by
  obtain ⟨Q,signed⟩ := cert
  exact ⟨Q,fun p m _ => signed p m⟩

/-- Honest histories as in `h`. Each faulty history keeps `h` at even slots and
adds `extra i` at slot `2*i+1`. -/
def extend (h : History c) (extra : Nat → Event) : History c :=
  ⟨fun p t => if c.faulty p then (if t % 2 = 0 then h.events p (t / 2) else extra (t / 2)) else h.events p t⟩

theorem extend_honest (extra : Nat → Event) {p : Nat} (honest : c.Honest p) :
    (extend h extra).events p = h.events p := by
  funext t
  simp [extend,show c.faulty p = false from honest]

theorem extend_faulty (extra : Nat → Event) {p : Nat} (faulty : c.faulty p = true) (i : Nat) :
    (extend h extra).events p (2*i+1) = extra i := by
  simp only [extend,faulty,if_true]
  rw [if_neg (by omega)]
  congr 1
  omega

theorem extend_covers (extra : Nat → Event) (p t : Nat) : ∃ t', (extend h extra).events p t' = h.events p t := by
  cases hf : c.faulty p with
  | false => exact ⟨t,by simp [extend,hf]⟩
  | true =>
    refine ⟨2*t,?_⟩
    simp only [extend,hf,if_true]
    rw [if_pos (by omega)]
    congr 1
    omega

private theorem certifiedMono {h' : History c} (covers : ∀ p t, ∃ t', h'.events p t' = h.events p t)
    {e : Event} (cert : Certified h e) : Certified h' e := by
  obtain ⟨Q,signed⟩ := cert
  refine ⟨Q,fun p m => ?_⟩
  obtain ⟨t,ht⟩ := signed p m
  obtain ⟨t',ht'⟩ := covers p t
  exact ⟨t',ht'.trans ht⟩

private def timeoutMono {h' : History c} (covers : ∀ p t, ∃ t', h'.events p t' = h.events p t)
    {w : Nat} (tc : TimeoutCert h w) : TimeoutCert h' w where
  signers := tc.signers
  reported := tc.reported
  high := tc.high
  signed p m := by
    obtain ⟨t,ht⟩ := tc.signed p m
    obtain ⟨t',ht'⟩ := covers p t
    exact ⟨t',ht'.trans ht⟩
  bounded := tc.bounded
  upper := tc.upper
  attained := tc.attained
  checked v x high := certifiedMono covers (tc.checked v x high)

/-- The honest signing rules survive any change of the faulty histories that
keeps every earlier event. -/
theorem rules_mono {h' : History c} (same : ∀ p, c.Honest p → h'.events p = h.events p)
    (covers : ∀ p t, ∃ t', h'.events p t' = h.events p t) (rules : HonestRules h) : HonestRules h' where
  signing p honest := by
    rw [same p honest]
    exact rules.signing p honest
  learned p honest t v x learned :=
    certifiedMono covers (rules.learned p honest t v x (by rw [← same p honest]; exact learned))
  justified p honest t w x prepared := by
    obtain ⟨tc,follows⟩ := rules.justified p honest t w x (by rw [← same p honest]; exact prepared)
    exact ⟨timeoutMono covers tc,follows⟩

private theorem lift {h' : History c} {e : Event} (cert : HonestCertified h e)
    (same : ∀ p, c.Honest p → h'.events p = h.events p)
    (faulty : ∀ p, c.faulty p = true → ∃ t, h'.events p t = e) : Certified h' e := by
  obtain ⟨Q,signed⟩ := cert
  refine ⟨Q,fun p m => ?_⟩
  cases hf : c.faulty p with
  | true => exact faulty p hf
  | false =>
    obtain ⟨t,ht⟩ := signed p m hf
    exact ⟨t,by rw [same p hf]; exact ht⟩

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
    refine ⟨extend h (fun _ => e),fun p honest => extend_honest _ honest,lift cert
      (fun p honest => extend_honest _ honest) (fun p faulty => ⟨1,extend_faulty _ faulty 0⟩)⟩
  · rintro ⟨h',same,cert⟩
    exact lower same cert

/-- Agreement from the honest members of two CommitQCs at one height, across
views. Faulty members' histories are arbitrary. -/
theorem agreement (rules : HonestRules h) {v w : Nat} {x y : Value}
    (first : HonestCertified h (.commit v x)) (second : HonestCertified h (.commit w y)) : x = y := by
  let h' := extend h (fun i => if i = 0 then .commit v x else .commit w y)
  have same : ∀ p, c.Honest p → h'.events p = h.events p := fun p honest => extend_honest _ honest
  exact Sumeragi.agreement (rules_mono same (extend_covers _) rules)
    (lift first same (fun p faulty => ⟨1,by simpa using extend_faulty (h := h) _ faulty 0⟩))
    (lift second same (fun p faulty => ⟨3,by simpa using extend_faulty (h := h) _ faulty 1⟩))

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

/-- Replacement of `VoteAuthentication.authenticated`: shares the receiver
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
  obtain ⟨t,signed⟩ := origin key f vote.sig member honest group (seen key f slot same) ok
  exact ⟨t,by rw [← same]; exact recorded key t f vote.sig signed group⟩

theorem exactRefine {n : Nat} {p : VotePool.Pool} {valid valid' : Vote → Prop} {agg x qc}
    (formed : VotePool.Exact n p valid agg x qc)
    (refine : ∀ i v, p x.fields.kind x.fields.view i = some v → valid v → v.fields = qc.fields → valid' v) :
    VotePool.Exact n p valid' agg x qc := by
  obtain ⟨size,unique,signers,aggs,covered⟩ := formed
  refine ⟨size,unique,signers,aggs,fun i m => ?_⟩
  obtain ⟨v,inVs,slot,good,idx,bound,same,rest⟩ := covered i m
  exact ⟨v,inVs,slot,refine i v slot good same,idx,bound,same,rest⟩

/-- Replacement of `VotePoolAgreement.certified`: the exact signer bitmap
yields an honest-member certificate. -/
theorem certified {valid : Vote → Prop} {p agg x qc} (auth : HonestAuthenticated h d valid)
    (formed : VotePool.Exact c.members.length p valid agg x qc) :
    d.matches qc.fields ∧ HonestCertified h (event qc.fields) := by
  let h' := extend h (fun _ => event qc.fields)
  have same : ∀ p, c.Honest p → h'.events p = h.events p := fun p honest => extend_honest _ honest
  have narrowed := exactRefine (valid' := fun v => valid v ∧ v.fields = qc.fields) formed
    (fun _ _ _ good same => ⟨good,same⟩)
  have lifted : VotePoolAgreement.Authenticated h' d (fun v => valid v ∧ v.fields = qc.fields) := by
    intro v ⟨good,fields⟩
    obtain ⟨dom,key,slot,signed⟩ := auth v good
    refine ⟨dom,key,slot,?_⟩
    cases hf : c.faulty key with
    | true => exact ⟨1,by rw [extend_faulty _ hf 0,fields]⟩
    | false =>
      obtain ⟨t,ht⟩ := signed hf
      exact ⟨t,by rw [same key hf]; exact ht⟩
  obtain ⟨dom,cert⟩ := VotePoolAgreement.certified lifted narrowed
  exact ⟨dom,lower same cert⟩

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

/-- Replacement of `VoteAuthentication.Formation`. The cryptographic premise is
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

/-- Replacement of `VoteAuthentication.Formation.certified`. -/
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
  have seen := stepSeen (agg := f.agg) (peer := f.sender) held (by simpa only [f.members] using f.seenHeld)
    f.arrival reentry (by simpa only [f.members] using f.seenReentry)
  rw [f.members] at exactQC seen
  have both := exactRefine exactQC (fun i v slot _ _ => (seen _ _ _ _ slot).2.2.2.2)
  have origin : HonestOrigin c (domain (f.nodes f.dest).core) f.backend f.log f.reached := by
    rw [f.installed]; exact f.origin
  have recorded : Recorded h (domain (f.nodes f.dest).core) f.log := by
    rw [f.installed]; exact f.recorded
  have auth := authenticated (f.nodes f.dest).core f.members f.usesBackend origin recorded
  rw [f.installed] at auth
  obtain ⟨dom,cert⟩ := certified auth both
  rw [same] at dom cert
  exact ⟨same,dom,cert⟩

/-- Replacement of `VoteAuthentication.commitAgreement`: two received
CommitQCs at the same instance, epoch and height agree across views. -/
theorem commitAgreement (rules : HonestRules h) (a b : Formation h d)
    (left : a.qc.fields.kind = .commit) (right : b.qc.fields.kind = .commit) :
    a.qc.fields.value = b.qc.fields.value := by
  obtain ⟨af,_,ac⟩ := a.certified
  obtain ⟨bf,_,bc⟩ := b.certified
  rw [← af] at ac
  rw [← bf] at bc
  exact agreement rules (by simpa [VotePoolAgreement.event,left] using ac)
    (by simpa [VotePoolAgreement.event,right] using bc)

/-- Replacement of `VoteAuthentication.commitBytes`. -/
theorem commitBytes (rules : HonestRules h) (a b : Formation h d) {left right : VotePreimage.Fields}
    (leftQC : a.qc.fields = project left) (rightQC : b.qc.fields = project right)
    (lc : left.kind = .commit) (rc : right.kind = .commit) :
    left.blockHash = right.blockHash ∧ left.result = right.result := by
  have agree := commitAgreement rules a b (by simpa [leftQC,project] using lc) (by simpa [rightQC,project] using rc)
  rw [leftQC,rightQC] at agree
  obtain ⟨block,result⟩ := Value.mk.inj agree
  exact ⟨Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective block),
    Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective result)⟩

/-- Every formation under the idealised premise is one under the new premise,
with every event counted as reached. -/
def Formation.ofOriginal (f : VoteAuthentication.Formation h d) : Formation h d where
  tx := f.tx
  link := f.link
  nodes := f.nodes
  dest := f.dest
  sender := f.sender
  vote := f.vote
  bytes := f.bytes
  turn := f.turn
  path := f.path
  members := f.members
  installed := f.installed
  backend := f.backend
  log := f.log
  usesBackend := f.usesBackend
  reached := fun _ _ _ => True
  origin := honestOrigin_of_original _ f.original
  recorded := f.recorded
  pool := f.pool
  agg := f.agg
  raiseStage := f.raiseStage
  held := f.held
  reentry := f.reentry
  seenHeld k w i v held := by
    obtain ⟨kind,view,idx,bound,_⟩ := f.held k w i v held
    exact ⟨kind,view,idx,bound,fun _ _ _ _ => trivial⟩
  seenReentry p s authentic _ k w i v held := by
    obtain ⟨kind,view,idx,bound,_⟩ := f.reentry p s authentic k w i v held
    exact ⟨kind,view,idx,bound,fun _ _ _ _ => trivial⟩
  arrival _ _ _ _ := trivial
  qc := f.qc
  formed := f.formed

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
          ReceivedQuorum.formed held raised (show (ReceivedQuorum.step r agg raise p (peer x) x).2 = some qc by simp [one])
        rw [one] at exactQC
        exact ⟨0,x,_,rfl,rfl,same,exactRefine exactQC (fun i v slot _ _ => (kept _ _ _ _ slot).2.2.2.2)⟩

/-- Replacement of `VoteAuthentication.burstCertificate`. Every vote of the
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
    (capacity : VotePool.quorum r.config.committee.length ≤ a.cap)
    (room : q.sinceBulk + VotePool.quorum r.config.committee.length < 2^32) :
    let n := VotePool.quorum r.config.committee.length
    ∃ queued ordered qc,
      IngressQuorum.admitBurst decode a q ((x::xs).map fun y => (peer y,encode y)) = some queued ∧
      ordered.Perm (x::xs) ∧ VoteIngress.drain every queued n = ordered.map (IngressQuorum.envelope peer) ∧
      ReceivedQuorum.run r agg raiseStage peer 0 VotePool.empty ordered = some (n,qc) ∧
      qc.fields = x.fields ∧ HonestCertified h (event x.fields) := by
  obtain ⟨vs,qc,perm,drained,result,same⟩ := IngressQuorum.queuedQuorum r agg raiseStage peer x xs q a.cap every
    fit valid current stage active available start capacity room
  have unchanged := (ReceivedQuorum.stableRun stage agg (fun p s => (p,s)) raiseStage peer vs _ _).trans result
  obtain ⟨_,_,_,_,_,_,exactQC⟩ := runFormsSeen (seen := Seen reached r) vs (fun _ _ held => held)
    (fun _ _ _ held => held) (VotePool.emptyCustody _ _) (VotePool.emptyCustody _ _)
    (fun y m => arrivals y (perm.mem_iff.mp m)) unchanged
  rw [members] at exactQC
  have cert := (certified (authenticated r members uses origin recorded) exactQC).2
  exact ⟨_,vs,qc,IngressQuorum.admittedFrames decode a peer encode q (x::xs) gates frames,
    perm,drained,result,same,same ▸ cert⟩

end Sumeragi.VoteOrigin
