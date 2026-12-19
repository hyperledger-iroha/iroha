import Sumeragi.FormationReentry
import Sumeragi.CompiledFormationProgram

/-! # Certificates a node forms on its own cast, on retry and from restored shares

Three formation paths that `VoteOrigin.Formation` does not cover, each stated
as a `FormationReentry.Formation`:

* `ownFormation`: `cast_vote` (votes.rs:351) pools the share `record_vote`
  just returned and `pool_insert` forms the certificate. The share counts by
  its signing event (`FormationReentry.ownCast`), not by the verifier. The
  stage callback that `pool_insert` receives is constrained only by a chain
  (`FormationReentry.Reentry`) from the call's state. `castState_formed`:
  the state-level cast (`FormationReentry.castState`) forms that same
  certificate and hands it to the consumer.
* `retryFormation`: the candidate loop of `retry_certificates` (votes.rs:208,
  compiled in `CompiledFormationProgram`) calls `try_form_qc` on pooled
  candidates. A certificate formed by one of these calls is formed by the same
  `try_form_qc` computation over the pool at that call, whose shares are each
  remote-verified or own-signed. A refused `try_form_qc` (including form_qc's
  AggregationFailed reported by `local_fault`) leaves pool and site unchanged
  (`FormationReentry.attempt`), so the shares are retried by the next pass.
* `restoredFormation`: `restore_round` (restart.rs:275, 351–356, 377–385)
  re-pools the restored Prepare that `record_vote` returns from the restored
  record. The named restart obligation is `RestoredSignature`: the restored
  record's Prepare signature was produced before the crash by this key over
  this Prepare and logged. Package `restart` discharges it.

`Witness` gives satisfiable four-validator instances: the local node's own
Commit share completes the quorum (`Witness.ownCommitCompletes`), an
aggregation refusal followed by a retry that forms (`Witness.retryCompletes`),
and the old formation of `VoteOrigin.Witness` at the new interface
(`Witness.fromOrigin`).

Hypotheses. C: cryptographic or fault-model assumption. R: statement about
repository Rust not derived here. O: the observation itself.

* `origin` C; `recorded` R (`record_vote` signs through the logged signer).
* `held`, `current` R: pool custody and the formation height at the call.
* `FreshLogged` R (signer primitive returns are logged signings by the key at
  the member index); `RetainedLogged` R (the reused signature was such a
  signing), replaced by `RestoredSignature` R for restored records. Together
  they give `FormationReentry.Step.own`'s single premise, that the issued
  signature is logged (`FormationReentry.issuedLogged'`).
* `record`, `signer`, `domain` R: record_vote reads the Core's record, signing
  identity and current instance, epoch and height.
* `raised`, `consumed` R: the stage callback and the certificate consumer are
  chains of `FormationReentry.Step`. `FormationReentry.stageRaise_reentry`,
  `castReentry` and `formAfter_reentry` derive them from chains of their
  parts.
* `formed`, `call` O: the compiled `pool_insert` or the compiled
  `retry_certificates` call returned the certificate.
* `perm` R: `BTreeMap::into_values` visits exactly the map's entries.
* `slots` R: the retry rows are the slot vectors of the pool. -/
namespace Sumeragi.CompiledFormation

open VoteAuthentication (Recorded project domain)
open VotePool (Vote Pool Custody QC Aggregate Site put)
open VotePoolAgreement (Domain event)
open CompiledSigningProgram (RecordInput RecordImage OwnVote recordVote retained)
open FormationReentry

variable {c : Committee} {h : History c} {d : Domain}

theorem sameHeight_eq (s : Site) (h0 : UInt64) :
    CompiledFormationProgram.sameHeight s h0 = VotePool.sameHeight s h0 := by
  unfold CompiledFormationProgram.sameHeight VotePool.sameHeight
  by_cases e : s.height = h0
  · cases ha : s.awaiting <;> simp [e]
  · simp [e]

/-! ## Own cast -/

/-- `cast_vote`'s `pool_insert` of the vote `record_vote` just returned forms
a certificate counted by the signing event of the own share. -/
theorem ownFormation (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : Recorded h d x.log) (agg : Aggregate) (raise : State → State) (s : State)
    (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) (record : s.record = i.safety)
    (signer : s.signer = some i.memberIndex.toNat)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
    (fresh : FreshLogged x i) (kept : RetainedLogged x i)
    (current : s.site.height = d.height) (held : Custody c.members.length s.pool (Counted x))
    (raised : Reentry c.members.length x
      {s with record := (recordVote i).safety, pool := put c.members.length s.pool (ownShare v)}
      (raise {s with record := (recordVote i).safety, pool := put c.members.length s.pool (ownShare v)}))
    {qc : QC}
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      (liftAt raise {s with record := (recordVote i).safety}) s.site s.pool (ownShare v)).2 = some qc) :
    ∃ f : Formation h d, f.ctx = x ∧ f.pool = s.pool ∧ f.vote = ownShare v ∧ f.qc = qc ∧ Own x f.vote ∧
      Step c.members.length x s
        {s with record := (recordVote i).safety, pool := put c.members.length s.pool (ownShare v)} := by
  have logged := issuedLogged' x i issued fresh (retainedLogged'_of kept)
  have own := (ownCast x i issued logged domain).2
  rw [CompiledPool.insert_eq held] at formed
  have premise := insertReentered (s := {s with record := (recordVote i).safety}) raise current held
    (.inr own) raised
  exact ⟨⟨x, origin, recorded, s.pool, held, agg, ownShare v, qc,
    .insert s.site (liftAt raise {s with record := (recordVote i).safety}) (.inr own) premise formed⟩,
    rfl, rfl, rfl, rfl, own, .own i v issued record rfl signer rfl domain logged rfl rfl⟩

/-- The state-level `pool_insert` tail (`FormationReentry.formAfter`) forms the
compiled `pool_insert`'s certificate and hands it to the consumer, at the
call's own state or the stage callback's result. -/
theorem formAfter_formed {n : Nat} {valid : Vote → Prop} {agg : Aggregate} {raise : State → State}
    {consume : QC → State → State} {s : State} {x : Vote} {qc : QC}
    (held : Custody n s.pool valid)
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) n (liftAt raise s)
      s.site s.pool x).2 = some qc) :
    (s.pool x.fields.kind x.fields.view x.signer).isSome = false ∧
    ∃ t, formAfter n agg raise consume s.site x {s with pool := put n s.pool x} = consume qc t ∧
      VotePool.tryForm n t.pool t.site.high agg x = some qc ∧
      (t = {s with pool := put n s.pool x} ∨ t = raise {s with pool := put n s.pool x}) := by
  rw [CompiledPool.insert_eq held] at formed
  unfold VotePool.insert at formed
  by_cases full : (s.pool x.fields.kind x.fields.view x.signer).isSome = true
  · simp [full] at formed
  · simp only [full, Bool.false_eq_true, if_false] at formed
    refine ⟨by simpa using full, ?_⟩
    unfold formAfter
    by_cases spread : VotePool.contagion n (put n s.pool x) s.site x = true
    · rw [if_pos spread] at formed
      simp only [liftAt] at formed
      rw [if_pos spread]
      by_cases same : VotePool.sameHeight (raise {s with pool := put n s.pool x}).site s.site.height = true
      · rw [if_pos same] at formed
        rw [if_pos same]
        refine ⟨_, ?_, formed, .inr rfl⟩
        unfold attempt
        rw [CompiledPool.tryForm_eq, formed]
      · rw [if_neg same] at formed
        cases formed
    · rw [if_neg spread] at formed
      have ok : VotePool.tryForm n (put n s.pool x) s.site.high agg x = some qc := formed
      rw [if_neg spread]
      refine ⟨_, ?_, ok, .inl rfl⟩
      simp only [attempt, CompiledPool.tryForm_eq, ok]

/-- `FormationReentry.castState` (record_vote, then cast_vote's pool_insert of
the vote just returned) forms exactly the certificate of the compiled
`pool_insert` that `ownFormation` takes as its observation, and hands it to
the consumer. -/
theorem castState_formed {n : Nat} {valid : Vote → Prop} {agg : Aggregate} {raise : State → State}
    {consume : QC → State → State} {i : RecordInput} {s : State} {v : OwnVote} {qc : QC}
    (held : Custody n s.pool valid) (issued : (recordVote i).vote = some v)
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) n
      (liftAt raise {s with record := (recordVote i).safety}) s.site s.pool (ownShare v)).2 = some qc) :
    ∃ t, castState n agg raise consume i s = consume qc t ∧
      VotePool.tryForm n t.pool t.site.high agg (ownShare v) = some qc ∧
      (t = {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)} ∨
        t = raise {s with record := (recordVote i).safety, pool := put n s.pool (ownShare v)}) := by
  obtain ⟨free, t, run, ok, which⟩ := formAfter_formed (s := {s with record := (recordVote i).safety})
    (raise := raise) (consume := consume) held formed
  refine ⟨t, ?_, ok, which⟩
  unfold castState
  simp only [issued]
  simp only at free
  rw [free]
  exact run

/-! ## Retry -/

theorem entryKeeps {L : List Vote} {v : Vote} (inL : v ∈ L) :
    ∀ m : List (Value × Nat × Vote), (∀ e ∈ m, e.2.2 ∈ L) →
      ∀ e ∈ CompiledFormationProgram.retryEntry v m, e.2.2 ∈ L
  | [], _, e, mem => by
    simp only [CompiledFormationProgram.retryEntry, List.mem_singleton] at mem
    subst mem
    exact inL
  | e₀ :: rest, all, e, mem => by
    unfold CompiledFormationProgram.retryEntry at mem
    split at mem
    · rcases List.mem_cons.mp mem with rfl | tail
      · exact all e₀ List.mem_cons_self
      · exact all e (List.mem_cons_of_mem _ tail)
    · rcases List.mem_cons.mp mem with rfl | tail
      · exact all _ List.mem_cons_self
      · exact entryKeeps inL rest (fun e m => all e (List.mem_cons_of_mem _ m)) e tail

theorem foldKeeps {L : List Vote} :
    ∀ (l : List Vote) (m : List (Value × Nat × Vote)), (∀ v ∈ l, v ∈ L) → (∀ e ∈ m, e.2.2 ∈ L) →
      ∀ e ∈ l.foldl (fun m v => CompiledFormationProgram.retryEntry v m) m, e.2.2 ∈ L
  | [], _, _, all => all
  | v :: rest, m, sub, all =>
    foldKeeps rest (CompiledFormationProgram.retryEntry v m) (fun w mem => sub w (List.mem_cons_of_mem _ mem))
      (entryKeeps (sub v List.mem_cons_self) m all)

/-- A candidate of one slot vector is one of its votes. -/
theorem retryRow_sound {order : List (Value × Nat × Vote) → List (Value × Nat × Vote)}
    (perm : ∀ m, (order m).Perm m) {q : Nat} {row : List (Option Vote)} {v : Vote}
    (picked : CompiledFormationProgram.retryRow order q row = some v) : some v ∈ row := by
  unfold CompiledFormationProgram.retryRow at picked
  obtain ⟨e, mem, pick⟩ := List.exists_of_findSome?_eq_some picked
  obtain ⟨entry, inOrder, rfl⟩ := List.mem_map.mp mem
  have vote := foldKeeps (L := row.filterMap id) (row.filterMap id) [] (fun _ m => m)
    (fun _ m => absurd m List.not_mem_nil) entry ((perm _).mem_iff.mp inOrder)
  unfold CompiledFormationProgram.retryPick at pick
  split at pick
  · simp only [Option.some.injEq] at pick
    subst pick
    simpa using vote
  · cases pick

theorem retryCandidates_sound {order : List (Value × Nat × Vote) → List (Value × Nat × Vote)}
    (perm : ∀ m, (order m).Perm m) {q : Nat} {rows : List (List (Option Vote))} {v : Vote}
    (mem : v ∈ CompiledFormationProgram.retryCandidates order q rows) : ∃ row ∈ rows, some v ∈ row := by
  obtain ⟨row, inRows, picked⟩ := List.mem_filterMap.mp mem
  exact ⟨row, inRows, retryRow_sound perm picked⟩

/-- Every call of the candidate loop runs on a state reached by the earlier
calls, on a candidate, and either at the loop's entry or after a call that
kept the height. -/
theorem retryCalls_reach {σ : Type} {R : σ → σ → Prop} (refl : ∀ s, R s s)
    (trans : ∀ {a b c}, R a b → R b c → R a c) (attempt : σ → Vote → σ) (stay : σ → Bool) :
    ∀ (vs : List Vote) (s : σ), (∀ u w, w ∈ vs → R s u → R u (attempt u w)) →
      ∀ t v, (t, v) ∈ CompiledFormationProgram.retryCalls attempt stay s vs →
        R s t ∧ v ∈ vs ∧ (t = s ∨ stay t = true)
  | [], s, _, t, v, mem => by simp [CompiledFormationProgram.retryCalls] at mem
  | w :: rest, s, step, t, v, mem => by
    simp only [CompiledFormationProgram.retryCalls, List.mem_cons] at mem
    rcases mem with first | later
    · obtain ⟨rfl, rfl⟩ := Prod.mk.inj first
      exact ⟨refl _, List.mem_cons_self, .inl rfl⟩
    · split at later
      · rename_i staying
        have one := step s w List.mem_cons_self (refl s)
        obtain ⟨reach, inRest, here⟩ := retryCalls_reach refl trans attempt stay rest (attempt s w)
          (fun u x m r => step u x (List.mem_cons_of_mem _ m) (trans one r)) t v later
        refine ⟨trans one reach, List.mem_cons_of_mem _ inRest, ?_⟩
        rcases here with rfl | yes
        · exact .inr staying
        · exact .inr yes
      · simp at later

/-- A certificate formed by a call of the compiled retry loop is formed by
`try_form_qc` over the pool at that call, which is in custody, from a pooled
candidate. -/
theorem retryFormation (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : Recorded h d x.log) (agg : Aggregate) (consume : QC → State → State)
    (order : List (Value × Nat × Vote) → List (Value × Nat × Vote)) (perm : ∀ m, (order m).Perm m)
    (q : Nat) (rows : List (List (Option Vote))) (s : State)
    (current : s.site.height = d.height) (held : Custody c.members.length s.pool (Counted x))
    (slots : ∀ row ∈ rows, ∀ v, some v ∈ row → ∃ k w i, s.pool k w i = some v)
    (consumed : ∀ u w qc, Reentry c.members.length x s u →
      VotePool.tryForm c.members.length u.pool u.site.high agg w = some qc →
      Reentry c.members.length x u (consume qc u))
    {t : State} {v : Vote}
    (call : (t, v) ∈ CompiledFormationProgram.retryCertificates State.site
      (attempt c.members.length agg consume) order q rows s)
    {qc : QC}
    (formed : CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      t.pool t.site.high v = some qc) :
    Reentry c.members.length x s t ∧
      ∃ f : Formation h d, f.ctx = x ∧ f.pool = t.pool ∧ f.vote = v ∧ f.qc = qc := by
  obtain ⟨reach, candidate, here⟩ := retryCalls_reach (R := Reentry c.members.length x) Reentry.refl
    Reentry.trans _ _ _ s (fun u w _ r => attempt_reentry fun qc formed => consumed u w qc r formed) t v call
  have hold := reach.inv ⟨by rw [current]; exact Nat.le_refl _, fun _ => held⟩
  have level : t.site.height = d.height := by
    rcases here with rfl | stayed
    · exact current
    · rw [sameHeight_eq] at stayed
      simp only [VotePool.sameHeight, Bool.and_eq_true, beq_iff_eq] at stayed
      exact stayed.1.1.trans current
  obtain ⟨row, inRows, slot⟩ := retryCandidates_sound perm candidate
  obtain ⟨k, w, j, pooled⟩ := slots row inRows v slot
  have counted : Counted x v := (held k w j v pooled).2.2.2.2
  rw [CompiledPool.tryForm_eq] at formed
  exact ⟨reach, ⟨x, origin, recorded, t.pool, hold.2 level, agg, v, qc, .retry t.site.high counted formed⟩,
    rfl, rfl, rfl, rfl⟩

/-! ## Restored shares -/

/-- The restart obligation for a record restored by `restore_round`: when its
Prepare is this record_vote call's candidate, its Prepare signature was
produced before the crash by the committee key at this member index over this
Prepare at the call's instance, epoch and height, and that signing is logged.
Package `restart` discharges it. -/
def RestoredSignature (x : Context c d) (i : RecordInput) : Prop :=
  ∀ r p sig, i.safety = some r → r.prepare = some p → r.signature = some sig → p = i.data.candidate →
    Logged x i.memberIndex.toNat (dataFields i.data) sig

theorem restored_retained {x : Context c d} {i : RecordInput} (restored : RestoredSignature x i) :
    RetainedLogged x i := by
  intro sig hit
  unfold CompiledSigningProgram.retained at hit
  cases hs : i.safety with
  | none => simp [hs] at hit
  | some r =>
    cases hp : r.prepare with
    | none => simp [hs, hp] at hit
    | some p =>
      by_cases m : CompiledSigningProgram.cacheMatches p i.data.candidate = true
      · simp [hs, hp, m] at hit
        exact restored r p sig hs hp hit ((CompiledSigning.cacheMatches_iff _ _).mp m)
      · simp [hs, hp, m, guard, failure] at hit

/-- The restored Prepare that record_vote returns from the restored record,
re-pooled by restore_round, forms a certificate under the restart obligation. -/
theorem restoredFormation (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : Recorded h d x.log) (agg : Aggregate) (raise : State → State) (s : State)
    (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) (record : s.record = i.safety)
    (signer : s.signer = some i.memberIndex.toNat)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
    (fresh : FreshLogged x i) (restored : RestoredSignature x i)
    (current : s.site.height = d.height) (held : Custody c.members.length s.pool (Counted x))
    (raised : Reentry c.members.length x
      {s with record := (recordVote i).safety, pool := put c.members.length s.pool (ownShare v)}
      (raise {s with record := (recordVote i).safety, pool := put c.members.length s.pool (ownShare v)}))
    {qc : QC}
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      (liftAt raise {s with record := (recordVote i).safety}) s.site s.pool (ownShare v)).2 = some qc) :
    ∃ f : Formation h d, f.ctx = x ∧ f.pool = s.pool ∧ f.vote = ownShare v ∧ f.qc = qc ∧ Own x f.vote := by
  obtain ⟨f, a, b, e, g, own, _⟩ := ownFormation x origin recorded agg raise s i issued record signer domain fresh
    (restored_retained restored) current held raised formed
  exact ⟨f, a, b, e, g, own⟩

/-! ## Four-validator instances

`VoteOrigin.Witness`: keys 0 to 3, key 3 faulty, height 9, view 0. The local
node is key 0. Keys 1 and 2 sent Commit X shares, which the receiver verified.
Its own Commit X share is signed through `record_vote` with the signature the
signing log records for key 0. -/
namespace Witness
open VoteOrigin.Witness (fx committee sign backend log reached receiver history share aggregate qcA X)

noncomputable def ctx : Context committee (domain receiver) where
  config := receiver.config
  members := rfl
  instanceId := rfl
  epoch := rfl
  backend := backend
  usesBackend := rfl
  log := log
  reached := reached

theorem remote (i : Nat) (slot : committee.members[i]? = some i) : Remote ctx (share fx i) :=
  ⟨rfl, VoteOrigin.Witness.shareValid slot rfl rfl, VoteOrigin.Witness.shareSeen slot ⟨rfl, .inl rfl⟩⟩

/-- record_vote's data for Commit X at the current instance, epoch and height. -/
def data : CompiledSigningProgram.VoteData := ⟨.commit, (project fx).instanceId, (project fx).epoch, 9, ⟨0, X⟩⟩

def signature : Nat := sign 0 (VotePreimage.encode fx)

/-- try_commit's record_vote call: the signer returns key 0's signature. -/
def input : RecordInput where
  data := data
  slot := 0
  memberIndex := 0
  safety := some {}
  high := none
  highTc := none
  execution := fun _ => none
  resultOf := fun _ => 0
  certified := fun _ => []
  keyPresent := fun _ => true
  signerPresent := fun _ => true
  signPrepare := fun _ _ _ _ => none
  signCommit := fun _ _ => some signature

def own : OwnVote := ⟨data, 0, signature⟩

theorem issued : (recordVote input).vote = some own := by
  rw [CompiledSigning.commitRecord input rfl]
  rfl

theorem ownShare_eq : ownShare own = share fx 0 := rfl

theorem fresh : FreshLogged ctx input := by
  refine ⟨fun _ _ none => (nomatch none), fun sig given => ?_⟩
  obtain rfl : signature = sig := Option.some.inj given
  exact ⟨0, rfl, 2, fx, show log 0 2 = some (fx, signature) by rfl, rfl⟩

theorem kept : RetainedLogged ctx input := by
  intro sig hit
  simp [CompiledSigningProgram.retained, input] at hit

/-- The issued signature is logged (`issuedLogged'`): `Step.own`'s premise. -/
theorem logged : Logged ctx input.memberIndex.toNat (dataFields input.data) own.signature :=
  issuedLogged' ctx input issued fresh (retainedLogged'_of kept)

def site0 : Site := {height := 9, view := 0, stage := 2, mine := some 0, proxy := 0, high := none}

/-- Keys 1 and 2's verified Commit X shares: one short of the quorum of 3. -/
def pool2 : Pool := put 4 (put 4 VotePool.empty (share fx 1)) (share fx 2)

def before : State := ⟨pool2, site0, some 0, some {}⟩

theorem held2 : Custody 4 pool2 (Counted ctx) :=
  VotePool.putCustody (VotePool.putCustody (VotePool.emptyCustody _ _) (.inl (remote 1 rfl))) (.inl (remote 2 rfl))

theorem short : VotePool.tryForm 4 pool2 none aggregate (share fx 1) = none := by decide +kernel

theorem ownForms : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n aggregate) 4
    (liftAt (fun t => t) {before with record := (recordVote input).safety}) site0 pool2 (ownShare own)).2 =
      some qcA := by
  rw [ownShare_eq]
  decide +kernel

/-- The local node's own Commit share completes the quorum. The certificate
is a `Formation` whose triggering share counts by its signing event. -/
theorem ownCommitCompletes :
    ∃ f : Formation history (domain receiver), f.pool = pool2 ∧ f.vote = share fx 0 ∧ f.qc = qcA ∧
      Own ctx f.vote ∧ f.qc.fields.kind = .commit ∧
      VotePool.tryForm 4 pool2 none aggregate (share fx 1) = none := by
  obtain ⟨f, _, hp, hv, hq, own, _⟩ := ownFormation ctx VoteOrigin.Witness.origin VoteOrigin.Witness.recorded
    aggregate (fun t => t) before input issued rfl rfl ⟨rfl, rfl, rfl⟩ fresh kept rfl held2 (.refl _) ownForms
  exact ⟨f, hp, hv.trans ownShare_eq, hq, own, by rw [hq]; rfl, short⟩

/-- An aggregate backend that refuses every input. -/
def refuse : Aggregate := fun _ => none

/-- After the refused own cast the pool holds all three shares. -/
def pool3 : Pool := put 4 pool2 (share fx 0)

def afterCast : State := ⟨pool3, site0, some 0, some {}⟩

/-- The own cast with a refusing aggregate forms nothing; the pool keeps the
own share (form_qc's refusal changes neither pool nor site). -/
theorem refused : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n refuse) 4
    (liftAt (fun t => t) {before with record := (recordVote input).safety}) site0 pool2 (ownShare own)).2 =
      none ∧
    (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n refuse) 4
    (liftAt (fun t => t) {before with record := (recordVote input).safety}) site0 pool2 (ownShare own)).1 =
      pool3 := by
  rw [ownShare_eq]
  exact ⟨by decide +kernel, rfl⟩

theorem castStep : Reentry 4 ctx before afterCast :=
  .single (.own input own issued rfl rfl rfl rfl ⟨rfl, rfl, rfl⟩ logged rfl rfl)

theorem held3 : Custody 4 pool3 (Counted ctx) :=
  VotePool.putCustody held2 (.inr ((ownCast ctx input issued logged ⟨rfl, rfl, rfl⟩).2))

/-- The slot vector of (view 0, Commit) in the pool. -/
def rows : List (List (Option Vote)) := [[some (share fx 0), some (share fx 1), some (share fx 2), none]]

theorem candidates : CompiledFormationProgram.retryCandidates id 3 rows = [share fx 0] := by decide +kernel

theorem slots : ∀ row ∈ rows, ∀ v, some v ∈ row → ∃ k w i, pool3 k w i = some v := by
  intro row mem v inRow
  simp only [rows, List.mem_singleton] at mem
  subst mem
  simp only [List.mem_cons, Option.some.injEq, reduceCtorEq, List.not_mem_nil, or_false] at inRow
  rcases inRow with rfl | rfl | rfl
  · exact ⟨.commit, 0, 0, by decide +kernel⟩
  · exact ⟨.commit, 0, 1, by decide +kernel⟩
  · exact ⟨.commit, 0, 2, by decide +kernel⟩

/-- commit_height followed by enter_height: the next height with a new pool. -/
def nextHeight (_ : QC) (t : State) : State := {t with pool := VotePool.empty, site := {t.site with height := 10}}

theorem retryForms : CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n aggregate) 4 pool3 none
    (share fx 0) = some qcA := by decide +kernel

/-- A retry completes the quorum after the aggregate refused at the own cast. -/
theorem retryCompletes :
    ∃ f : Formation history (domain receiver), f.pool = pool3 ∧ f.vote = share fx 0 ∧ f.qc = qcA ∧
      (afterCast, share fx 0) ∈ CompiledFormationProgram.retryCertificates State.site
        (attempt 4 aggregate nextHeight) id 3 rows afterCast ∧
      Reentry 4 ctx before afterCast := by
  have call : (afterCast, share fx 0) ∈ CompiledFormationProgram.retryCertificates State.site
      (attempt 4 aggregate nextHeight) id 3 rows afterCast := by
    unfold CompiledFormationProgram.retryCertificates
    rw [candidates]
    simp [CompiledFormationProgram.retryCalls]
  obtain ⟨_, f, _, hp, hv, hq⟩ := retryFormation (h := history) ctx VoteOrigin.Witness.origin
    VoteOrigin.Witness.recorded aggregate nextHeight id (fun _ => List.Perm.refl _) 3 rows afterCast rfl held3
    slots (fun _ _ _ _ _ => .single (.later (by show (9 : UInt64).toNat < (10 : UInt64).toNat; decide)))
    call retryForms
  exact ⟨f, hp, hv, hq, call, castStep⟩

/-! ### Own Commit formed inside the stage callback

At stage 0, key 1's verified Commit share raises contagion. `pool_insert`
calls `raise_stage(2)`; its try_prepare returns at a guard and its try_commit
casts key 0's Commit share, whose nested `pool_insert` forms the CommitQC.
`commit_height` and `enter_height` then move the Core to height 10 with a new
pool, and the outer `pool_insert` returns at its same-height guard. The whole
callback is a `Reentry` chain, and the certificate formed inside it is a
`Formation`. -/

def site1 : Site := {height := 9, view := 0, stage := 0, mine := some 0, proxy := 2, high := none}

def poolOne : Pool := put 4 VotePool.empty (share fx 2)

def entry : State := ⟨poolOne, site1, some 0, some {}⟩

/-- try_commit inside raise_stage: record_vote, then cast_vote of the share. -/
def commitCast (t : State) : State := castState 4 aggregate (fun u => u) nextHeight input t

def stage : State → State := stageRaise (fun t => t) commitCast 2

/-- The state after the outer `pool_insert` write of key 1's share. -/
def written : State := {entry with pool := put 4 poolOne (share fx 1)}

def bumped : State := {written with site := {site1 with stage := 2}}

theorem heldWritten : Custody 4 written.pool (Counted ctx) :=
  VotePool.putCustody (VotePool.putCustody (VotePool.emptyCustody _ _) (.inl (remote 2 rfl))) (.inl (remote 1 rfl))

theorem innerForms : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n aggregate) 4
    (liftAt (fun t => t) {bumped with record := (recordVote input).safety}) bumped.site bumped.pool
      (ownShare own)).2 = some qcA := by
  rw [ownShare_eq]
  decide +kernel

theorem commitChain : Reentry 4 ctx bumped (commitCast bumped) := by
  refine castReentry rfl rfl ⟨rfl, rfl, rfl⟩ (fun _ hv => issuedLogged' ctx input hv fresh (retainedLogged'_of kept))
    ?_ ?_
  · intro v hv spread
    rw [issued] at hv
    obtain rfl := Option.some.inj hv
    rw [ownShare_eq] at spread
    exact absurd spread (by decide +kernel)
  · intro _ _ _ _ _ _
    exact .single (.later (by show (9 : UInt64).toNat < (10 : UInt64).toNat; decide))

theorem nestedOwnCommit :
    VotePool.contagion 4 written.pool site1 (share fx 1) = true ∧
    (VotePool.insert 4 aggregate (liftAt stage entry) site1 poolOne (share fx 1)).2 = none ∧
    (stage written).site.height = 10 ∧
    Reentry 4 ctx entry (stage written) ∧
    ∃ f : Formation history (domain receiver), f.pool = bumped.pool ∧ f.vote = share fx 0 ∧ f.qc = qcA ∧
      Own ctx f.vote := by
  have spread : VotePool.contagion 4 written.pool site1 (share fx 1) = true := by decide +kernel
  have outer : (VotePool.insert 4 aggregate (liftAt stage entry) site1 poolOne (share fx 1)).2 = none := by
    decide +kernel
  have left : (stage written).site.height = 10 := by decide +kernel
  have write : Step 4 ctx entry written := .remote (share fx 1) (remote 1 rfl) rfl rfl rfl
  have chain : Reentry 4 ctx written (stage written) := stageRaise_reentry (.refl _) commitChain
  obtain ⟨f, _, hp, hv, hq, own, _⟩ := ownFormation ctx VoteOrigin.Witness.origin VoteOrigin.Witness.recorded
    aggregate (fun t => t) bumped input issued rfl rfl ⟨rfl, rfl, rfl⟩ fresh kept rfl heldWritten (.refl _)
    innerForms
  exact ⟨spread, outer, left, .step write chain, f, hp, hv.trans ownShare_eq, hq, own⟩

/-- `VoteOrigin.Witness.first`, a remote-vote formation, at the new interface. -/
theorem fromOrigin :
    ∃ g : Formation history (domain receiver), g.qc = qcA ∧ g.vote = share fx 0 :=
  ⟨Formation.ofOrigin VoteOrigin.Witness.first, rfl, rfl⟩

/-- Every CommitQC formed at this domain, on any path, agrees with the remote
formation of `VoteOrigin.Witness.first`. -/
theorem agreesWithOrigin (f : Formation history (domain receiver)) (kind : f.qc.fields.kind = .commit) :
    f.qc.fields.value = X :=
  commitAgreement VoteOrigin.Witness.rules.honestMember f (Formation.ofOrigin VoteOrigin.Witness.first) kind rfl

end Witness

end Sumeragi.CompiledFormation

