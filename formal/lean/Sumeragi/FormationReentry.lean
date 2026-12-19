import Sumeragi.CompiledPool
import Sumeragi.CompiledSigning

/-! # Re-entrant local certificate formation

`VoteOrigin.Formation` covers a certificate that a receiver forms when a remote
vote completes a quorum, and only when the stage callback keeps pool custody
for every pool and site. That callback has type `Pool → Site → Pool × Site`.
It carries no signing identity or safety record, so a callback that signs and
one that returns at a guard look the same, and a callback that leaves the
height refutes the custody field (`CompiledPool.Witness.successorCounterexample`).

This module replaces it by an interface that the reducer satisfies.

* A share counts (`Counted`) if this receiver verified it (`Remote`: the
  receiver's verifier accepted it and the verification event was reached), or
  if this node's own key signed it (`Own`: the signing log has a signing of
  the share's fields by the committee key at the share's index, with the
  share's signature). An own share is authenticated by its signing event, not
  by the verifier. Nothing assumes that a locally signed share would verify.
* `Call` is one formation call: `pool_insert` of a counted share (with the
  stage callback constrained only at that call, and only when the call
  continues at the same height), or `try_form_qc` on a counted share against
  the current pool (`retry_certificates`, `restore_round`).
* `Formation` is a formed certificate with the signature-origin premise and
  pool custody. `Formation.certified` and `commitAgreement` are the two uses
  of `VoteOrigin.Formation`. `Formation.ofOrigin` maps every
  `VoteOrigin.Formation` (in particular each one `CompiledPool.stableFormation`
  builds) to a `Formation` with the same certificate, vote, pool and aggregate.
* `State` holds the pool, the site, the receiver's signing identity and its
  safety record. `Step` is one reducer write between two calls: `keep` (no
  share added, same height and signer: stage, lock, timeout and persistence
  writes, `route`, `local_fault`, an occupied slot), `own` (`record_vote`
  followed by `cast_vote`'s `pool_insert` of the vote just signed), `remote`
  (`on_vote`'s `pool_insert` of a verified share) and `later` (any change
  that ends above the formation height: `commit_height` then `enter_height`,
  and everything after). `Reentry` is a finite chain of steps.
* `Reentry.inv`: along every chain the pool is in custody whenever the site is
  at the formation height. `reentered` turns a chain from a call's state to the
  callback's result into the `Call.insert` premise. `stageRaise_project` shows
  the state-level `raise_stage` projects to the compiled
  `CompiledPoolProgram.raiseStage`, and `stageRaise_reentry`, `castReentry`
  and `formAfter_reentry` compose chains through try_prepare, try_commit,
  cast_vote, the nested `pool_insert`, `try_form_qc` and the certificate
  consumer. A refused `try_form_qc` changes neither pool nor site (`attempt`).

Hypotheses. C: cryptographic or fault-model assumption. R: statement about
repository Rust not derived here. O: the observation itself.

* `Formation.origin` C (`VoteOrigin.HonestOrigin` over `ctx.reached`);
  `Formation.recorded` R (`record_vote` signs through the logged signer).
* `Context.members`, `instanceId`, `epoch`, `usesBackend` R (configuration
  projection, as in `VoteOrigin.Formation`).
* `Formation.held` R: the pool is in custody at the call. `Reentry.inv`
  derives it along every chain of steps from one that is.
* `Remote` premises R (`on_vote` verified the share before pooling it).
* `Step.own`'s `logged` R: the signature of the vote `record_vote` returned
  is logged as a signing of the call's vote fields under the committee key at
  its member index (signer slot and member index agree). Only the returned
  signature is constrained. `issuedLogged'` derives it from `FreshLogged`
  (every signature the signer primitives return to the call is logged) and
  `RetainedLogged'` (on a Prepare cache hit, the record's retained signature
  is logged); `VotePoolShares.issued_logged` derives it from the run under the
  derived log. For a restored record `RetainedLogged` is the restart
  obligation `RestoredSignature` of `CompiledFormation`. -/
namespace Sumeragi.FormationReentry

open VoteAuthentication (Backend Log Recorded project verify domain)
open VotePool (Vote Pool Custody QC Aggregate Site put)
open VotePoolAgreement (Domain event)
open CompiledSigningProgram (RecordInput RecordImage OwnVote VoteData recordVote retained)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Counted shares -/

/-- The receiver's configuration, verifier, signing log and reached
verification events at the formation domain. -/
structure Context (c : Committee) (d : Domain) where
  config : ReceiveVote.Config
  members : config.committee = c.members
  instanceId : config.instanceId = d.instanceId
  epoch : config.epoch = d.epoch
  backend : Backend
  usesBackend : config.verify = verify backend
  log : Log
  reached : VoteOrigin.Reached

/-- The receiver reached the verification of this share. -/
def SeenBy (x : Context c d) (v : Vote) : Prop :=
  ∀ key f, x.config.committee[v.signer]? = some key → project f = v.fields →
    x.reached key (VotePreimage.encode f) v.sig

/-- A share this receiver verified at the formation height. -/
def Remote (x : Context c d) (v : Vote) : Prop :=
  v.fields.height = d.height ∧ ReceiveVote.Valid x.config v ∧ SeenBy x v

/-- The committee key at index `m` signed fields `g`, producing `sig`. -/
def Logged (x : Context c d) (m : Nat) (g : VotePool.Fields) (sig : Nat) : Prop :=
  ∃ key, c.members[m]? = some key ∧ ∃ t f, x.log key t = some (f, sig) ∧ project f = g

/-- A share of this domain signed by the committee key at its index. -/
def Own (x : Context c d) (v : Vote) : Prop :=
  d.matches v.fields ∧ Logged x v.signer v.fields v.sig

def Counted (x : Context c d) (v : Vote) : Prop := Remote x v ∨ Own x v

theorem Remote.domain {x : Context c d} {v : Vote} (r : Remote x v) : d.matches v.fields :=
  ⟨r.2.1.1.trans x.instanceId, r.2.1.2.1.trans x.epoch, r.1⟩

theorem Counted.domain {x : Context c d} {v : Vote} (k : Counted x v) : d.matches v.fields :=
  k.elim Remote.domain (·.1)

/-- Verified and own shares are attributed for honest keys. The remote case
uses the signature-origin premise; the own case uses only its signing event. -/
theorem authenticated (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : Recorded h d x.log) : VoteOrigin.HonestAuthenticated h d (Counted x) := by
  intro v counted
  rcases counted with ⟨height, ⟨inst, ep, key, slot, accepted⟩, seen⟩ | ⟨dom, key, slot, t, f, logged, same⟩
  · rw [x.usesBackend] at accepted
    obtain ⟨f, same, ok⟩ := VoteOrigin.verify_some accepted
    have group : d.matches v.fields := ⟨inst.trans x.instanceId, ep.trans x.epoch, height⟩
    have group' : d.matches (project f) := by rw [same]; exact group
    refine ⟨group, key, x.members ▸ slot, fun honest => ?_⟩
    have member : key ∈ c.members := by
      rw [← x.members]
      exact List.mem_of_getElem? slot
    obtain ⟨t, sig, signed⟩ := origin key f v.sig member honest group' (seen key f slot same) ok
    exact ⟨t, by rw [← same]; exact recorded key t f sig signed group'⟩
  · have dom' : d.matches (project f) := by rw [same]; exact dom
    exact ⟨dom, key, slot, fun _ => ⟨t, by rw [← same]; exact recorded key t f v.sig logged dom'⟩⟩

theorem custodyMono {n : Nat} {p : Pool} {a b : Vote → Prop} (held : Custody n p a)
    (imp : ∀ v, a v → b v) : Custody n p b := by
  intro k w i v slot
  obtain ⟨kind, view, idx, bound, ok⟩ := held k w i v slot
  exact ⟨kind, view, idx, bound, imp v ok⟩

/-! ## Formation calls -/

/-- One formation call. `insert` is `pool_insert` of a counted share; its stage
callback is constrained only at this call's pool and site, and only when the
call continues at the same height. `retry` is `try_form_qc` on a counted share
against the current pool. -/
inductive Call (n : Nat) (x : Context c d) (pool : Pool) (agg : Aggregate) (vote : Vote) (qc : QC) : Prop where
  | insert (site : Site) (raise : ReceivedQuorum.Raise) (counted : Counted x vote)
      (reentered : VotePool.contagion n (put n pool vote) site vote = true →
        VotePool.sameHeight (raise (put n pool vote) site).2 site.height = true →
        Custody n (raise (put n pool vote) site).1 (Counted x))
      (formed : (VotePool.insert n agg raise site pool vote).2 = some qc)
  | retry (high : Option UInt64) (counted : Counted x vote)
      (formed : VotePool.tryForm n pool high agg vote = some qc)

/-- The certificate a call returns has exactly q distinct counted inputs from
the pool the call forms against. -/
theorem Call.exact {n : Nat} {x : Context c d} {pool : Pool} {agg : Aggregate} {vote : Vote} {qc : QC}
    (held : Custody n pool (Counted x)) (call : Call n x pool agg vote qc) :
    Counted x vote ∧ ∃ p, VotePool.Exact n p (Counted x) agg vote qc := by
  cases call with
  | insert site raise counted reentered formed =>
    refine ⟨counted, ?_⟩
    have added := VotePool.putCustody held counted
    unfold VotePool.insert at formed
    by_cases full : (pool vote.fields.kind vote.fields.view vote.signer).isSome = true
    · simp [full] at formed
    · simp only [full, Bool.false_eq_true, if_false] at formed
      by_cases spread : VotePool.contagion n (put n pool vote) site vote = true
      · rw [if_pos spread] at formed
        have inner := reentered spread
        cases raised : raise (put n pool vote) site with
        | mk after site' =>
          rw [raised] at formed inner
          dsimp only at formed inner
          by_cases same : VotePool.sameHeight site' site.height = true
          · rw [if_pos same] at formed
            exact ⟨after, VotePool.tryFormExact (inner same) formed⟩
          · rw [if_neg same] at formed
            cases formed
      · rw [if_neg spread] at formed
        exact ⟨_, VotePool.tryFormExact added formed⟩
  | retry high counted formed =>
    exact ⟨counted, _, VotePool.tryFormExact held formed⟩

/-- A certificate formed by one call at the receiver, with the signature-origin
premise and pool custody at the call. -/
structure Formation {c : Committee} (h : History c) (d : Domain) where
  ctx : Context c d
  origin : VoteOrigin.HonestOrigin c d ctx.backend ctx.log ctx.reached
  recorded : Recorded h d ctx.log
  pool : Pool
  held : Custody c.members.length pool (Counted ctx)
  agg : Aggregate
  vote : Vote
  qc : QC
  call : Call c.members.length ctx pool agg vote qc

/-- Every share counted in a formed certificate is a verified or own-signed
vote of a distinct committee member for its value: the certificate is in the
domain and known from its honest members. -/
theorem Formation.certified (f : Formation h d) :
    f.qc.fields = f.vote.fields ∧ d.matches f.vote.fields ∧ HonestCertified h (event f.vote.fields) := by
  obtain ⟨counted, p, exactQC⟩ := f.call.exact f.held
  have same := exactQC.triggerFields c.nonempty (fun v good =>
    ⟨good.domain.1.trans counted.domain.1.symm, good.domain.2.1.trans counted.domain.2.1.symm,
      good.domain.2.2.trans counted.domain.2.2.symm⟩)
  obtain ⟨dom, cert⟩ := VoteOrigin.certified (authenticated f.ctx f.origin f.recorded) exactQC
  rw [same] at dom cert
  exact ⟨same, dom, cert⟩

/-- Two formed CommitQCs of one domain agree, whichever calls formed them. -/
theorem commitAgreement (rules : HonestMemberRules h) (a b : Formation h d)
    (left : a.qc.fields.kind = .commit) (right : b.qc.fields.kind = .commit) :
    a.qc.fields.value = b.qc.fields.value := by
  obtain ⟨af, _, ac⟩ := a.certified
  obtain ⟨bf, _, bc⟩ := b.certified
  rw [← af] at ac
  rw [← bf] at bc
  have ac' : HonestCertified h (.commit a.qc.fields.view.toNat a.qc.fields.value) := by
    simpa [VotePoolAgreement.event, left] using ac
  have bc' : HonestCertified h (.commit b.qc.fields.view.toNat b.qc.fields.value) := by
    simpa [VotePoolAgreement.event, right] using bc
  exact honestAgreement rules ac' bc'

/-- The agreement conclusion at the Rust byte-array boundary. -/
theorem commitBytes (rules : HonestMemberRules h) (a b : Formation h d) {left right : VotePreimage.Fields}
    (leftQC : a.qc.fields = project left) (rightQC : b.qc.fields = project right)
    (lc : left.kind = .commit) (rc : right.kind = .commit) :
    left.blockHash = right.blockHash ∧ left.result = right.result := by
  have agree := commitAgreement rules a b (by simpa [leftQC, project] using lc) (by simpa [rightQC, project] using rc)
  rw [leftQC, rightQC] at agree
  obtain ⟨block, result⟩ := Value.mk.inj agree
  exact ⟨Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective block),
    Vector.toList_inj.mp (VoteAuthentication.byteIdentity_injective result)⟩

/-! ## The old interface implies the new one -/

theorem step_insert {r : ReceivedQuorum.Receiver} {agg : Aggregate} {raise : ReceivedQuorum.Raise}
    {p : Pool} {peer : Nat} {x : Vote} {qc : QC}
    (yes : (ReceivedQuorum.step r agg raise p peer x).2 = some qc) :
    (VotePool.insert r.config.committee.length agg raise r.site p x).2 = some qc := by
  unfold ReceivedQuorum.step at yes
  split at yes
  · cases decision : (ReceiveVote.receive r.config {r.core with votes := p} peer x).decision <;>
      simp only [decision] at yes <;> try contradiction
    case pool y =>
      obtain ⟨rfl, _⟩ := (ReceiveVote.pooled_iff ..).mp decision
      exact yes
  · contradiction

theorem originDomain (f : VoteOrigin.Formation h d) :
    (f.nodes f.dest).core.config.instanceId = d.instanceId ∧ (f.nodes f.dest).core.config.epoch = d.epoch ∧
      (f.nodes f.dest).core.core.height = d.height := by
  have e := f.installed
  exact ⟨congrArg Domain.instanceId e, congrArg Domain.epoch e, congrArg Domain.height e⟩

/-- The receiver's context of an old formation. -/
def originContext (f : VoteOrigin.Formation h d) : Context c d where
  config := (f.nodes f.dest).core.config
  members := f.members
  instanceId := (originDomain f).1
  epoch := (originDomain f).2.1
  backend := f.backend
  usesBackend := f.usesBackend
  log := f.log
  reached := f.reached

theorem originRemote {f : VoteOrigin.Formation h d} {v : Vote} (auth : (f.nodes f.dest).core.authentic v)
    (seen : VoteOrigin.Seen f.reached (f.nodes f.dest).core v) : Remote (originContext f) v :=
  ⟨auth.1.trans (originDomain f).2.2, auth.2, fun key g slot same => seen key g slot same⟩

theorem originYes (f : VoteOrigin.Formation h d) :
    (ReceivedQuorum.step (f.nodes f.dest).core f.agg f.raiseStage f.pool f.sender f.vote).2 = some f.qc := by
  simpa only [VoteExchange.certificateAt, f.path.serviced, Option.bind_some, VoteIngress.Envelope] using f.formed

theorem originVote (f : VoteOrigin.Formation h d) : (f.nodes f.dest).core.authentic f.vote := by
  obtain ⟨_, _, height, _, valid, _, _⟩ := ReceivedQuorum.formed
    (by simpa only [f.members] using f.held) (by simpa only [f.members] using f.reentry) (originYes f)
  exact ⟨height, valid⟩

theorem originCall (f : VoteOrigin.Formation h d) :
    Call c.members.length (originContext f) f.pool f.agg f.vote f.qc := by
  let r := (f.nodes f.dest).core
  have both := VoteOrigin.custodyAnd f.held f.seenHeld
  have bothAdded := VotePool.putCustody (x := f.vote) both ⟨originVote f, f.arrival⟩
  refine .insert r.site f.raiseStage (.inl (originRemote (originVote f) f.arrival)) ?_ ?_
  · intro _ _
    have auth := f.reentry _ r.site (VoteOrigin.custodyLeft bothAdded)
    have seen := f.seenReentry _ r.site (VoteOrigin.custodyLeft bothAdded) (VoteOrigin.custodyRight bothAdded)
    exact custodyMono (VoteOrigin.custodyAnd auth seen) fun v ok => .inl (originRemote ok.1 ok.2)
  · have yes := step_insert (originYes f)
    rw [f.members] at yes
    exact yes

/-- Every old formation is a formation at the new interface, with the same
certificate, vote, pool, aggregate, log and reached events. -/
def Formation.ofOrigin (f : VoteOrigin.Formation h d) : Formation h d where
  ctx := originContext f
  origin := f.origin
  recorded := f.recorded
  pool := f.pool
  held := custodyMono (VoteOrigin.custodyAnd f.held f.seenHeld) fun _ ok => .inl (originRemote ok.1 ok.2)
  agg := f.agg
  vote := f.vote
  qc := f.qc
  call := originCall f

theorem Formation.ofOrigin_spec (f : VoteOrigin.Formation h d) :
    (Formation.ofOrigin f).qc = f.qc ∧ (Formation.ofOrigin f).vote = f.vote ∧
      (Formation.ofOrigin f).pool = f.pool ∧ (Formation.ofOrigin f).agg = f.agg ∧
      (Formation.ofOrigin f).ctx.log = f.log ∧ (Formation.ofOrigin f).ctx.reached = f.reached ∧
      (Formation.ofOrigin f).ctx.config = (f.nodes f.dest).core.config :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- `CompiledPool.stableFormation`, at the new interface. -/
theorem stableFormation (actual : ReceivedQuorum.Raise) {c : Committee} (h : History c) (d : Domain)
    (old : ∃ f : VoteOrigin.Formation h d, f.raiseStage = CompiledPool.quietRaise ∧
      (CompiledPool.delivery (f.nodes f.dest).core f.agg actual f.pool f.sender f.vote).2 = some f.qc) :
    ∃ g : Formation h d, ∃ f : VoteOrigin.Formation h d, g = Formation.ofOrigin f ∧ g.qc = f.qc ∧
      (CompiledPool.delivery (f.nodes f.dest).core f.agg actual f.pool f.sender f.vote).2 = some g.qc := by
  obtain ⟨f, _, out⟩ := old
  exact ⟨_, f, rfl, rfl, out⟩

/-! ## Signing identity and safety record -/

/-- The Core state at a formation boundary: pool, site, signing identity
(member index of the selected key) and safety record. -/
structure State where
  pool : Pool
  site : Site
  signer : Option Nat
  record : Option RecordImage

def kindOf : CompiledSigningProgram.Phase → VotePool.Kind
  | .prepare => .prepare
  | .commit => .commit

/-- The pool fields of record_vote's vote data. -/
def dataFields (g : VoteData) : VotePool.Fields :=
  ⟨kindOf g.phase, g.instanceId, g.epoch, g.height, g.candidate.view, g.candidate.value⟩

/-- The share `cast_vote` passes to `pool_insert`. -/
def ownShare (v : OwnVote) : Vote := ⟨dataFields v.data, v.memberIndex.toNat, v.signature⟩

/-- The execution admission that record_vote passes to the Prepare signer. -/
def admission (i : RecordInput) : Nat := (i.execution i.data.candidate.value.blockHash).join.getD 0

/-- Every signature the signer primitives return to this record_vote call is
logged as a signing of the call's vote fields under the committee key at the
call's member index. -/
def FreshLogged (x : Context c d) (i : RecordInput) : Prop :=
  (∀ b sig, i.signPrepare i.slot i.data b (admission i) = some sig →
    Logged x i.memberIndex.toNat (dataFields i.data) sig) ∧
  (∀ sig, i.signCommit i.slot i.data = some sig → Logged x i.memberIndex.toNat (dataFields i.data) sig)

/-- The record's retained Prepare signature reused on a cache hit is logged
as a signing of the call's vote fields under the key at its member index. -/
def RetainedLogged (x : Context c d) (i : RecordInput) : Prop :=
  ∀ sig, retained i = some sig → Logged x i.memberIndex.toNat (dataFields i.data) sig

/-- The signature of a vote record_vote returns is the retained one or one the
signer primitives returned. -/
theorem issuedSignature (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) :
    retained i = some v.signature ∨ (∃ b, i.signPrepare i.slot i.data b (admission i) = some v.signature) ∨
      i.signCommit i.slot i.data = some v.signature := by
  have known {o : Option Nat} (some : o.isSome = true) : o = Option.some (o.getD 0) := by
    cases o <;> simp_all
  let good (out : CompiledSigningProgram.RecordResult) := ∀ w : OwnVote, out.vote = some w →
    retained i = some w.signature ∨ (∃ b, i.signPrepare i.slot i.data b (admission i) = some w.signature) ∨
      i.signCommit i.slot i.data = some w.signature
  have branch {p : Prop} [Decidable p] {yes no : CompiledSigningProgram.RecordResult}
      (l : p → good yes) (r : ¬p → good no) : good (if p then yes else no) := by
    by_cases hp : p
    · rw [if_pos hp]; exact l hp
    · rw [if_neg hp]; exact r hp
  suffices ok : good (recordVote i) from ok v issued
  unfold recordVote
  dsimp only
  repeat' (apply branch <;> intro _)
  all_goals
    intro w hw
    simp only [Option.some.injEq, reduceCtorEq] at hw
  all_goals subst hw
  all_goals first
    | exact .inl (known (by assumption))
    | exact .inr (.inl ⟨true, known (by assumption)⟩)
    | exact .inr (.inl ⟨false, known (by assumption)⟩)
    | exact .inr (.inr (known (by assumption)))

/-- A Commit vote's signature is the one the Commit signer returned. -/
theorem commit_vote (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v)
    (phase : i.data.phase = .commit) : i.signCommit i.slot i.data = some v.signature := by
  unfold recordVote at issued
  have other : (CompiledSigningProgram.Phase.commit == CompiledSigningProgram.Phase.prepare) = false := rfl
  simp only [phase, other, Bool.false_eq_true, if_false] at issued
  split at issued
  · next reply =>
    simp only [Option.some.injEq] at issued
    rw [← issued]
    cases o : i.signCommit i.slot i.data with
    | none => simp [o] at reply
    | some y => rfl
  · cases issued

/-- The retained signature is read only by a Prepare call (`record_vote`'s Commit branch never
reads it), so only a Prepare call owes it. -/
def RetainedLogged' (x : Context c d) (i : RecordInput) : Prop :=
  i.data.phase = .prepare → RetainedLogged x i

theorem retainedLogged'_of {x : Context c d} {i : RecordInput} (kept : RetainedLogged x i) :
    RetainedLogged' x i := fun _ => kept

theorem retainedLogged'_commit (x : Context c d) {i : RecordInput}
    (phase : i.data.phase = .commit) : RetainedLogged' x i := by
  intro p
  rw [phase] at p
  cases p

/-- `issuedSignature` with the retained case guarded by the Prepare phase. -/
theorem issuedSignature' (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) :
    (i.data.phase = .prepare ∧ retained i = some v.signature) ∨
      (∃ b, i.signPrepare i.slot i.data b (admission i) = some v.signature) ∨
      i.signCommit i.slot i.data = some v.signature := by
  cases hp : i.data.phase with
  | commit => exact .inr (.inr (commit_vote i issued hp))
  | prepare =>
    rcases issuedSignature i issued with r | p | m
    · exact .inl ⟨rfl, r⟩
    · exact .inr (.inl p)
    · exact .inr (.inr m)

/-- **The issued signature is logged** under `FreshLogged` and `RetainedLogged'`: the premise
of `Step.own` from the two signer-side premises. -/
theorem issuedLogged' (x : Context c d) (i : RecordInput) {v : OwnVote}
    (issued : (recordVote i).vote = some v) (fresh : FreshLogged x i) (kept : RetainedLogged' x i) :
    Logged x i.memberIndex.toNat (dataFields i.data) v.signature := by
  rcases issuedSignature' i issued with ⟨p, r⟩ | ⟨b, s⟩ | m
  · exact kept p _ r
  · exact fresh.1 b _ s
  · exact fresh.2 _ m

/-- The share `cast_vote` pools is the vote `record_vote` just returned
(`CompiledSigning.castOrder`, `recordStep`), and its signing event (`logged`: the issued
signature is logged for the call's fields under the key at its member index) makes it an own
share of this domain. No verifier is involved. -/
theorem ownCast (x : Context c d) (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v)
    (logged : Logged x i.memberIndex.toNat (dataFields i.data) v.signature)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height) :
    CompiledSigningProgram.castEffects (recordVote i) = (recordVote i).effects ++ [.route v, .pool v] ∧
      Own x (ownShare v) := by
  obtain ⟨data, index, _⟩ := CompiledSigning.recordStep i issued
  refine ⟨CompiledSigning.castOrder _ issued, ?_, ?_⟩
  · show (dataFields v.data).instanceId = d.instanceId ∧ (dataFields v.data).epoch = d.epoch ∧
      (dataFields v.data).height = d.height
    rw [data]
    exact domain
  · show Logged x v.memberIndex.toNat (dataFields v.data) v.signature
    rw [data, index]
    exact logged

/-! ## Re-entrant steps -/

/-- One reducer write between two formation boundaries. -/
inductive Step (n : Nat) (x : Context c d) : State → State → Prop where
  /-- Adds no share and keeps the height and the signing identity: stage,
  view, lock, timeout and record writes, routing, `local_fault`, a refused
  `try_form_qc`, an occupied slot. -/
  | keep {s t : State} (sub : ∀ k w i v, t.pool k w i = some v → s.pool k w i = some v)
      (height : t.site.height = s.site.height) (signer : t.signer = s.signer) : Step n x s t
  /-- `record_vote` at this state's record and signing identity, then
  `cast_vote`'s `pool_insert` write of the vote just returned, whose signature is
  logged for the call's fields under the key at its member index (`logged`). -/
  | own {s t : State} (i : RecordInput) (v : OwnVote) (issued : (recordVote i).vote = some v)
      (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
      (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
      (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
      (logged : Logged x i.memberIndex.toNat (dataFields i.data) v.signature)
      (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v)) : Step n x s t
  /-- `on_vote`'s `pool_insert` write of a share this receiver verified. -/
  | remote {s t : State} (v : Vote) (verified : Remote x v) (height : t.site.height = s.site.height)
      (signer : t.signer = s.signer) (pool : t.pool = put n s.pool v) : Step n x s t
  /-- Any change that ends above the formation height: `commit_height` and
  `enter_height`, which replace the pool, and everything after. -/
  | later {s t : State} (beyond : d.height.toNat < t.site.height.toNat) : Step n x s t

/-- A finite chain of steps. -/
inductive Reentry (n : Nat) (x : Context c d) : State → State → Prop where
  | refl (s : State) : Reentry n x s s
  | step {s t u : State} (first : Step n x s t) (rest : Reentry n x t u) : Reentry n x s u

theorem Reentry.trans {n : Nat} {x : Context c d} {s t u : State}
    (a : Reentry n x s t) (b : Reentry n x t u) : Reentry n x s u := by
  induction a with
  | refl => exact b
  | step first _ ih => exact .step first (ih b)

theorem Reentry.single {n : Nat} {x : Context c d} {s t : State} (st : Step n x s t) : Reentry n x s t :=
  .step st (.refl t)

/-- At or above the formation height, and in custody while at it. -/
def Inv (n : Nat) (x : Context c d) (s : State) : Prop :=
  d.height.toNat ≤ s.site.height.toNat ∧ (s.site.height = d.height → Custody n s.pool (Counted x))

theorem Step.inv {n : Nat} {x : Context c d} {s t : State} (st : Step n x s t) (hold : Inv n x s) :
    Inv n x t := by
  cases st with
  | keep sub height _ =>
    refine ⟨by rw [height]; exact hold.1, fun current => ?_⟩
    have prior := hold.2 (height.symm.trans current)
    intro k w i v slot
    exact prior k w i v (sub k w i v slot)
  | own i v issued _ _ _ _ domain logged height pool =>
    refine ⟨by rw [height]; exact hold.1, fun current => ?_⟩
    rw [pool]
    exact VotePool.putCustody (hold.2 (height.symm.trans current)) (.inr (ownCast x i issued logged domain).2)
  | remote v verified height _ pool =>
    refine ⟨by rw [height]; exact hold.1, fun current => ?_⟩
    rw [pool]
    exact VotePool.putCustody (hold.2 (height.symm.trans current)) (.inl verified)
  | later beyond =>
    exact ⟨Nat.le_of_lt beyond, fun current => absurd (congrArg UInt64.toNat current) (by omega)⟩

theorem Reentry.inv {n : Nat} {x : Context c d} {s t : State} (run : Reentry n x s t) (hold : Inv n x s) :
    Inv n x t := by
  induction run with
  | refl => exact hold
  | step first _ ih => exact ih (first.inv hold)

/-- A chain from a custodied state at the formation height ends in custody
when it ends at the same height. -/
theorem reentered {n : Nat} {x : Context c d} {s t : State} (current : s.site.height = d.height)
    (held : Custody n s.pool (Counted x)) (run : Reentry n x s t) :
    VotePool.sameHeight t.site s.site.height = true → Custody n t.pool (Counted x) := by
  intro same
  have hold := run.inv ⟨by rw [current]; exact Nat.le_refl _, fun _ => held⟩
  simp only [VotePool.sameHeight, Bool.and_eq_true, beq_iff_eq] at same
  exact hold.2 (same.1.1.trans current)

/-! ## The reducer's callbacks are chains -/

/-- A state-level callback at one Core state, as the pool/site callback that
`VotePool.insert` and `CompiledPoolProgram.raiseStage` take. -/
def liftAt (f : State → State) (s : State) : ReceivedQuorum.Raise :=
  fun p site => ((f {s with pool := p, site := site}).pool, (f {s with pool := p, site := site}).site)

/-- The `Call.insert` premise from a chain that starts at the call's state
after its pool write. -/
theorem insertReentered {n : Nat} {x : Context c d} {pool : Pool} {vote : Vote} {s : State}
    (raise : State → State) (current : s.site.height = d.height) (held : Custody n pool (Counted x))
    (counted : Counted x vote)
    (run : Reentry n x {s with pool := put n pool vote} (raise {s with pool := put n pool vote})) :
    VotePool.contagion n (put n pool vote) s.site vote = true →
    VotePool.sameHeight (liftAt raise s (put n pool vote) s.site).2 s.site.height = true →
    Custody n (liftAt raise s (put n pool vote) s.site).1 (Counted x) := by
  intro _ same
  exact reentered (s := {s with pool := put n pool vote}) current (VotePool.putCustody held counted) run same

/-- `raise_stage(target)` at the Core state: the stage write, `try_prepare`,
and `try_commit` when try_prepare left the height unchanged. -/
def stageRaise (prepare commit : State → State) (target : UInt8) (s : State) : State :=
  if decide (target ≤ s.site.stage) || s.site.awaiting then s else
    if VotePool.sameHeight (prepare {s with site := {s.site with stage := target}}).site s.site.height then
      commit (prepare {s with site := {s.site with stage := target}})
    else prepare {s with site := {s.site with stage := target}}

/-- Its pool/site projection is the compiled `raise_stage` with the two
signing calls' actual projected poststates. -/
theorem stageRaise_project (prepare commit : State → State) (target : UInt8) (s : State) :
    liftAt (stageRaise prepare commit target) s s.pool s.site =
      CompiledPoolProgram.raiseStage (liftAt prepare s)
        (liftAt commit (prepare {s with site := {s.site with stage := target}})) target s.pool s.site := by
  unfold liftAt stageRaise CompiledPoolProgram.raiseStage
  by_cases guard : (decide (target ≤ s.site.stage) || s.site.awaiting) = true
  · simp only [guard, if_true]
  · simp only [guard, Bool.false_eq_true, if_false]
    by_cases same : VotePool.sameHeight (prepare {s with site := {s.site with stage := target}}).site
      s.site.height = true
    · simp only [same, if_true]
    · simp only [same, Bool.false_eq_true, if_false]

theorem stageRaise_reentry {n : Nat} {x : Context c d} {prepare commit : State → State} {target : UInt8}
    {s : State}
    (prepared : Reentry n x {s with site := {s.site with stage := target}}
      (prepare {s with site := {s.site with stage := target}}))
    (committed : Reentry n x (prepare {s with site := {s.site with stage := target}})
      (commit (prepare {s with site := {s.site with stage := target}}))) :
    Reentry n x s (stageRaise prepare commit target s) := by
  have bump : Step n x s {s with site := {s.site with stage := target}} :=
    .keep (fun _ _ _ _ slot => slot) rfl rfl
  unfold stageRaise
  split
  · exact .refl s
  · split
    · exact .step bump (prepared.trans committed)
    · exact .step bump prepared

/-- The stage callback `pool_insert` receives on contagion is `raise_stage(2)`.
Chains through its try_prepare and try_commit give the `Call.insert` premise
for it, whatever those calls sign, form or enter. -/
theorem stageReentered {n : Nat} {x : Context c d} {prepare commit : State → State} {pool : Pool}
    {vote : Vote} {s : State} (current : s.site.height = d.height) (held : Custody n pool (Counted x))
    (counted : Counted x vote)
    (prepared : Reentry n x {s with pool := put n pool vote, site := {s.site with stage := 2}}
      (prepare {s with pool := put n pool vote, site := {s.site with stage := 2}}))
    (committed : Reentry n x (prepare {s with pool := put n pool vote, site := {s.site with stage := 2}})
      (commit (prepare {s with pool := put n pool vote, site := {s.site with stage := 2}}))) :
    VotePool.contagion n (put n pool vote) s.site vote = true →
    VotePool.sameHeight (liftAt (stageRaise prepare commit 2) s (put n pool vote) s.site).2 s.site.height = true →
    Custody n (liftAt (stageRaise prepare commit 2) s (put n pool vote) s.site).1 (Counted x) :=
  insertReentered _ current held counted (stageRaise_reentry prepared committed)

/-- `try_form_qc` at the Core state followed by the certificate consumer
(`cache_cert_qc`, then `on_qc` or `commit_height`). On a refusal, including
`form_qc`'s AggregationFailed reported through `local_fault`, pool and site are
unchanged and the shares stay pooled for `retry_certificates`. -/
def attempt (n : Nat) (agg : Aggregate) (consume : QC → State → State) (s : State) (v : Vote) : State :=
  match CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n agg) n s.pool s.site.high v with
  | some qc => consume qc s
  | none => s

theorem attempt_reentry {n : Nat} {x : Context c d} {agg : Aggregate} {consume : QC → State → State}
    {s : State} {v : Vote}
    (consumed : ∀ qc, VotePool.tryForm n s.pool s.site.high agg v = some qc → Reentry n x s (consume qc s)) :
    Reentry n x s (attempt n agg consume s v) := by
  unfold attempt
  rw [CompiledPool.tryForm_eq]
  cases formed : VotePool.tryForm n s.pool s.site.high agg v with
  | none => exact .refl s
  | some qc => exact consumed qc formed

/-- `pool_insert` after its slot check and write: contagion, the stage
callback, the same-height guard, `try_form_qc` and the consumer. -/
def formAfter (n : Nat) (agg : Aggregate) (raise : State → State) (consume : QC → State → State)
    (start : Site) (v : Vote) (added : State) : State :=
  if VotePool.contagion n added.pool start v then
    if VotePool.sameHeight (raise added).site start.height then attempt n agg consume (raise added) v
    else raise added
  else attempt n agg consume added v

theorem formAfter_reentry {n : Nat} {x : Context c d} {agg : Aggregate} {raise : State → State}
    {consume : QC → State → State} {start : Site} {v : Vote} {added : State}
    (raised : VotePool.contagion n added.pool start v = true → Reentry n x added (raise added))
    (consumed : ∀ t qc, Reentry n x added t → VotePool.tryForm n t.pool t.site.high agg v = some qc →
      Reentry n x t (consume qc t)) :
    Reentry n x added (formAfter n agg raise consume start v added) := by
  unfold formAfter
  by_cases spread : VotePool.contagion n added.pool start v = true
  · have run := raised spread
    rw [if_pos spread]
    split
    · exact run.trans (attempt_reentry fun qc formed => consumed _ qc run formed)
    · exact run
  · rw [if_neg spread]
    exact attempt_reentry fun qc formed => consumed _ qc (.refl added) formed

/-- `cast_vote` at the Core state: `record_vote`'s record write, `route` (no
pool or site write) and `pool_insert` of the vote just returned. -/
def castState (n : Nat) (agg : Aggregate) (raise : State → State) (consume : QC → State → State)
    (i : RecordInput) (s : State) : State :=
  match (recordVote i).vote with
  | none => {s with record := (recordVote i).safety}
  | some v =>
    if (s.pool (ownShare v).fields.kind (ownShare v).fields.view (ownShare v).signer).isSome then
      {s with record := (recordVote i).safety}
    else formAfter n agg raise consume s.site (ownShare v)
      {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)}

/-- A cast is a chain when its nested stage callback and consumer are. -/
theorem castReentry {n : Nat} {x : Context c d} {agg : Aggregate} {raise : State → State}
    {consume : QC → State → State} {i : RecordInput} {s : State}
    (record : s.record = i.safety) (signer : s.signer = some i.memberIndex.toNat)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
    (logged : ∀ v, (recordVote i).vote = some v → Logged x i.memberIndex.toNat (dataFields i.data) v.signature)
    (raised : ∀ v, (recordVote i).vote = some v →
      VotePool.contagion n (put n s.pool (ownShare v)) s.site (ownShare v) = true →
      Reentry n x {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)}
        (raise {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)}))
    (consumed : ∀ v, (recordVote i).vote = some v → ∀ t qc,
      Reentry n x {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)} t →
      VotePool.tryForm n t.pool t.site.high agg (ownShare v) = some qc → Reentry n x t (consume qc t)) :
    Reentry n x s (castState n agg raise consume i s) := by
  have recordOnly : Step n x s {s with record := (recordVote i).safety} :=
    .keep (fun _ _ _ _ slot => slot) rfl rfl
  unfold castState
  split
  · exact .single recordOnly
  · rename_i v issued
    split
    · exact .single recordOnly
    · have first : Step n x s {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)} :=
        .own i v issued record rfl signer rfl domain (logged v issued) rfl rfl
      exact .step first (formAfter_reentry (raised v issued) (consumed v issued))

/-! ## The callback that refutes the old interface -/

/-- The try_prepare of `CompiledPool.Witness.successorCounterexample`: it pools
a share and moves the site to height 10. -/
def successorPrepare (n : Nat) (successor : Vote) (t : State) : State :=
  {t with pool := CompiledPoolProgram.poolPut n t.pool successor, site := {t.site with height := 10}}

/-- That callback refutes `VoteOrigin.Formation.reentry`. At the new interface
it is a chain (one `later` step) from any state at height 9, so the
`Call.insert` premise holds for it there. -/
theorem successorCallback {n : Nat} {x : Context c d} (successor : Vote) (s : State) (nine : d.height = 9) :
    Reentry n x s (stageRaise (successorPrepare n successor) (fun t => t) 2 s) := by
  have step : ∀ t : State, Reentry n x t (successorPrepare n successor t) := fun t =>
    .single (.later (by rw [nine]; show (9 : UInt64).toNat < (10 : UInt64).toNat; decide))
  exact stageRaise_reentry (step _) (.refl _)

end Sumeragi.FormationReentry

