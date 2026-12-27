import Sumeragi.CompiledOnVote
import Sumeragi.CompiledRules

/-! # The share premises of `FormationReentry.Step`, from compiled calls and the run

`CompiledRules.FormedQc` derives vote-pool custody from a chain of derived steps
(`VotePoolShares.CReentry`, stated in `CompiledRules` §4a with `OwnKey`, `logged_of_event`,
`issued_logged`, `RetainedSignature`, `Step.own'`, `Reentry.ownCommit'` and `Step.remote'`). In a
`FormedQc` the log is the derived one, `x.log = voteLog C H B.dom B.sigs`.
`FormationReentry.Step.own` has one signer-side premise, `logged`: the issued signature is
logged for the call's fields under the key at its member index.

* **Logged from the history** (`logged_of_event`, `issued_logged`). Under the derived log, a
  signature is logged for fields `g` under the key at member index `m` as soon as the honest
  key's history has `g`'s event at some index `u` and `B.sigs key u` is that signature.
* **Only the issued signature matters** (`recordVote_trim`, `fresh_trim`, `kept_trim`).
  `FreshLogged` quantifies over every signature the signer primitives *could* return to the
  call, for both execution flags; `trim i v` restricts them to the issued signature, and
  `record_vote` returns the same result on the trimmed input. This is why `Step.own` asks only
  for the issued signature (`FormationReentry.issuedLogged'` derives it from `FreshLogged` and
  `RetainedLogged'`).
* **`RetainedLogged` for a Commit is refuted** (`retained_commit_refuted`). The Commit branch of
  `record_vote` never reads the retained signature, but `retained i` still reads the Prepare
  reservation, which matches a Commit's candidate in the ordinary run. Under the derived log
  `RetainedLogged` then asks that the *Prepare* signature be the signature of a *Commit* event.
  `Step.own` no longer takes `RetainedLogged`, and an own Commit cast is a single plain
  `Step.own` (`Reentry.ownCommit'`).
* **The event of the issued vote** (`written_event`, `prepare_written`, `commit_written`,
  `released_event`). The stretch that calls `record_vote` writes the vote's event at its own
  index when it writes a new reservation or a Commit; otherwise (a Prepare cache hit) the vote's
  event is earlier and is found by `follows`'s release clause (`entry_released`).
* **Derived constructors**: `FormationReentry.Step.ownPrepare'`, `callRemote`, and
  `CompiledRules.FormedQc.ofCompiled`.

Hypothesis classes as in the report: [obs] an input or result of one compiled call, [fault]
the fault model, [rust] a statement about the Rust not derived here. -/
namespace Sumeragi.VotePoolShares

open CompiledSigningProgram (RecordInput RecordResult OwnVote VoteData Phase recordVote retained
  persistImage prepareStep PrepareInput PrepCall castEffects)
open CompiledSigning (runPrepareCast prepareFromRecord commitCallee commitData appendAt)
open CompiledSigningTrace (voteEvent prepareEvent)
open CompiledViewInvariant (VState extend Neutral follows')
open CompiledRules (Base Entry ETrace EStep voteLog fields_unique FormedQc)
open FormationReentry (Context Logged FreshLogged RetainedLogged Step Reentry State dataFields ownShare
  admission Own Counted Remote Call Inv)
open VoteAuthentication (project)
open VotePoolAgreement (Domain event)
open VotePool (Vote put)
open CompiledJustify (Digests QcSound)

variable {C : Committee} {H : History C}

/-! ## 1. Only the issued signature matters -/

/-- The call with both signer primitives answering the issued signature. -/
def trim (i : RecordInput) (v : OwnVote) : RecordInput :=
  {i with signPrepare := fun _ _ _ _ => some v.signature, signCommit := fun _ _ => some v.signature}

theorem retained_trim (i : RecordInput) (v : OwnVote) : retained (trim i v) = retained i := rfl

/-- The fields `record_vote` reads, other than the two primitives, are the call's. -/
theorem trim_fields (i : RecordInput) (v : OwnVote) :
    (trim i v).data = i.data ∧ (trim i v).slot = i.slot ∧ (trim i v).memberIndex = i.memberIndex ∧
      (trim i v).safety = i.safety ∧ (trim i v).high = i.high ∧ (trim i v).highTc = i.highTc ∧
      (trim i v).execution = i.execution ∧ (trim i v).resultOf = i.resultOf ∧
      (trim i v).certified = i.certified ∧ (trim i v).keyPresent = i.keyPresent ∧
      (trim i v).signerPresent = i.signerPresent ∧
      (trim i v).signPrepare = (fun _ _ _ _ => some v.signature) ∧
      (trim i v).signCommit = (fun _ _ => some v.signature) :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- `record_vote` returns the same result on the trimmed input: on the path that issued `v`
the primitive that ran returned `v`'s signature, and no other primitive answer is read. -/
theorem recordVote_trim (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) :
    recordVote (trim i v) = recordVote i := by
  let good (out : RecordResult) := ∀ w : OwnVote, out.vote = some w → recordVote (trim i w) = out
  have branch {p : Prop} [Decidable p] {yes no : RecordResult} (l : p → good yes) (r : ¬p → good no) :
      good (if p then yes else no) := by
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
  all_goals
    clear branch issued
    unfold recordVote
    simp only [retained_trim]
    dsimp only [trim]
    simp [*]

theorem admission_trim (i : RecordInput) (v : OwnVote) : admission (trim i v) = admission i := rfl

/-- **`FreshLogged` of the trimmed call** from the issued signature being logged. -/
theorem fresh_trim {d : Domain} (x : Context C d) (i : RecordInput) (v : OwnVote)
    (logged : Logged x i.memberIndex.toNat (dataFields i.data) v.signature) : FreshLogged x (trim i v) := by
  refine ⟨fun _ sig signed => ?_, fun sig signed => ?_⟩
  · cases Option.some.inj signed
    exact logged
  · cases Option.some.inj signed
    exact logged

/-- On a Prepare cache hit `record_vote` returns the retained signature itself. -/
theorem retained_issued (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v)
    (phase : i.data.phase = .prepare) {sig : Nat} (r : retained i = some sig) : sig = v.signature := by
  unfold recordVote at issued
  simp only [phase, r, beq_self_eq_true, Option.isSome_some, if_true, Option.getD_some,
    Option.some.injEq] at issued
  rw [← issued]

/-- **`RetainedLogged` of a Prepare call** from the issued signature being logged. -/
theorem kept_trim {d : Domain} (x : Context C d) (i : RecordInput) {v : OwnVote}
    (issued : (recordVote i).vote = some v) (phase : i.data.phase = .prepare)
    (logged : Logged x i.memberIndex.toNat (dataFields i.data) v.signature) : RetainedLogged x (trim i v) := by
  intro sig r
  rw [retained_trim] at r
  rw [retained_issued i issued phase r]
  exact logged

/-! ## 2. The Commit phase under the old interface -/

/-- **`RetainedLogged` is refuted** for a call whose record retains a signature `sig` (for a
Commit call: the Prepare signature of the reservation the Commit's candidate matches) unless
some event of the call's fields in a history carries `sig`. In the ordinary run the only such
event is the Commit itself, whose signature is the Commit signer's. -/
theorem retained_commit_refuted {B : Base C H} (x : Context C B.dom) (log : x.log = voteLog C H B.dom B.sigs)
    (i : RecordInput) {sig : Nat} (r : retained i = some sig)
    (distinct : ∀ key u, H.events key u = event (dataFields i.data) → B.sigs key u ≠ sig) :
    ¬ RetainedLogged x i := by
  intro kept
  obtain ⟨key, _, u, f, logged, same⟩ := kept sig r
  rw [log] at logged
  obtain ⟨_, _, ev, signed⟩ := CompiledRules.voteLog_some logged
  rw [same] at ev
  exact distinct key u ev.symm signed.symm

/-! ## 3. The event of the issued vote in the run -/

/-- The input of the `record_vote` call inside a Prepare stretch (`runPrepareCast`): the
reservation and cleared or kept signature from `try_prepare`, persisted, and the Prepare data of
the reserved candidate. -/
def castInput (controls : PrepareInput) (base : RecordInput) : Option RecordInput :=
  let step := prepareStep (prepareFromRecord controls base)
  match step.calls, base.safety with
  | [.persist, .cast _ c], some old =>
    let reserved := {old with prepare := step.previous, signature := step.cached}
    some {base with data := {base.data with phase := .prepare, candidate := c},
                    safety := (persistImage base.high base.highTc (some reserved)).1}
  | _, _ => none

theorem castInput_eq {controls : PrepareInput} {base : RecordInput} {me : Nat} {c : PrepareReservation.Vote}
    {old : CompiledSigningProgram.RecordImage}
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    (safety : base.safety = some old) :
    castInput controls base = some
      {base with
        data := {base.data with phase := .prepare, candidate := c}
        safety := (persistImage base.high base.highTc (some
          {old with
            prepare := (prepareStep (prepareFromRecord controls base)).previous
            signature := (prepareStep (prepareFromRecord controls base)).cached})).1} := by
  unfold castInput
  dsimp only
  rw [calls, safety]

theorem castInput_data {controls : PrepareInput} {base : RecordInput} {me : Nat} {c : PrepareReservation.Vote}
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    {i : RecordInput} (link : castInput controls base = some i) :
    i.data = {base.data with phase := .prepare, candidate := c} := by
  unfold castInput at link
  dsimp only at link
  rw [calls] at link
  cases hs : base.safety with
  | none => simp [hs] at link
  | some old =>
    simp only [hs, Option.some.injEq] at link
    rw [← link]

/-- The Prepare stretch's result is `record_vote` of its input. -/
theorem run_cast {controls : PrepareInput} {base : RecordInput} {out : RecordResult}
    {log : List CompiledSigningProgram.VoteEffect} (run : runPrepareCast controls base = some (out, log))
    {i : RecordInput} (link : castInput controls base = some i) : out = recordVote i := by
  unfold runPrepareCast at run
  unfold castInput at link
  dsimp only at run link
  split at run
  · next c old hc hs =>
    simp only [hc, hs, persistImage, Option.some.injEq] at link
    simp only [persistImage, Option.some.injEq, Prod.mk.injEq] at run
    rw [← run.1, ← link]
  · cases run

/-- **[derived] A stretch writes its event at its index.** If an evidenced trace is followed by
a stretch with event `e`, and the extended stream agrees with the key's history up to the
stretch's index `m`, the history has `e` at `m`. -/
theorem written_event {key m : Nat} {h : Nat → Event} {e : Event}
    (agree : ∀ t ≤ m, appendAt h m e t = H.events key t) : H.events key m = e := by
  rw [← agree m (Nat.le_refl _)]
  simp [appendAt]

/-- **A fresh Prepare is written by its own stretch**: when the record did not already hold
the reservation, the stretch's event is the issued vote's event. -/
theorem prepare_written {controls : PrepareInput} {base : RecordInput} {me : Nat} {c : PrepareReservation.Vote}
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    {i : RecordInput} (link : castInput controls base = some i) {v : OwnVote}
    (issued : (recordVote i).vote = some v) (fresh : base.safety.bind (·.prepare) ≠ some c) :
    prepareEvent (base.safety.bind (·.prepare)) c = voteEvent v ∧ i.data.phase = .prepare := by
  have idata := castInput_data calls link
  obtain ⟨vdata, _, _⟩ := CompiledSigning.recordStep i issued
  refine ⟨?_, by rw [idata]⟩
  simp only [prepareEvent, if_neg fresh, voteEvent, vdata, idata]

/-- **A Commit is written by its own stretch** (`Neutral.commit`): the stretch's event is the
issued vote's event. -/
theorem commit_written {base : RecordInput} {view : SigningRefinement.View} {x : Value} {v : OwnVote}
    (issued : (recordVote (commitCallee base view x)).vote = some v) :
    (Event.commit view.val x) = voteEvent v ∧ (commitCallee base view x).data.phase = .commit := by
  obtain ⟨vdata, _, _⟩ := CompiledSigning.recordStep _ issued
  refine ⟨?_, rfl⟩
  have small : view.val < UInt64.size := view.isLt
  simp only [voteEvent, vdata, commitCallee, commitData, UInt64.toNat_ofNat_of_lt' small]

/-- Every release of an evidenced trace from a compiled entry is an event of its stream at or
before the release (`follows`, at each entry). -/
theorem entry_released {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    (e : Entry B D base cut s₀) {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)}
    (tr : ETrace B D base cut s₀ h n s rel) : ∀ y k, (y, k) ∈ rel → ∃ u ≤ k, h u = y := by
  cases e with
  | fresh i c t other σ none =>
    exact (follows' CompiledRules.idle_follows (CompiledRules.unrestored_matches i c t other σ none)
      (CompiledRules.unrestored_inv i c t other σ none) tr.vtrace).2.2.1
  | restored pre raw preRun d R i c t env record found core denote slots tipLink setting same topo conflict key
      other σ₀ call before after slot member sign sum reads images =>
    have pr := CompiledRules.traced_sound pre.sound.1 pre.sound.2 preRun
    exact (RestoredViewInvariant.entered_restored_follows same topo conflict key other σ₀ call before after slot
      member sign pr.1 sum reads images (EntryCases.entrySignals_matches env found)
      (EntryCases.entrySignals_signer env found) (EntryCases.entrySignals_oldView i c t env record)
      tr.vtrace).2.2.1
  | general _ _ _ initial entry inv₀ _ => exact (follows' initial entry inv₀ tr.vtrace).2.2.1

/-- **[obs] link** The run releases vote `v` at index `k`: an evidenced trace from a compiled
entry whose stream agrees with the key's history up to `k` has `(voteEvent v, k)` among its
releases. -/
def Released (B : Base C H) (D : Digests H) (key : Nat) (v : OwnVote) (k : Nat) : Prop :=
  ∃ base cut s₀, Entry B D base cut s₀ ∧ ∃ h n s rel, ETrace B D base cut s₀ h n s rel ∧
    (voteEvent v, k) ∈ rel ∧ ∀ t ≤ k, h t = H.events key t

/-- **The released vote's event is in the history**, at or before its release. -/
theorem released_event {B : Base C H} {D : Digests H} {key : Nat} {v : OwnVote} {k : Nat}
    (r : Released B D key v k) : ∃ u ≤ k, H.events key u = voteEvent v := by
  obtain ⟨_, _, _, e, h, _, _, _, tr, mem, agree⟩ := r
  obtain ⟨u, le, hu⟩ := entry_released e tr _ _ mem
  exact ⟨u, le, (agree u le).symm.trans hu⟩

/-- The last stretch of a trace releases each vote of its output at its index. -/
theorem released_last {B : Base C H} {D : Digests H} {key : Nat} {base : Nat → Event} {cut : Nat}
    {s₀ : VState} {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)} {e : Event}
    {out : List Event} {v : OwnVote} (entry : Entry B D base cut s₀) (tr : ETrace B D base cut s₀ h n s rel)
    (st : EStep B D s [(e, out)] s') (mem : voteEvent v ∈ out)
    (agree : ∀ t ≤ n, appendAt h n e t = H.events key t) : Released B D key v n :=
  ⟨base, cut, s₀, entry, _, _, _, _, ETrace.step tr st,
    List.mem_append_right _ (List.mem_map.mpr ⟨_, mem, rfl⟩), agree⟩

/-- A Prepare stretch releases the vote of its `record_vote` call. -/
theorem prepare_releases {controls : PrepareInput} {base : RecordInput} {out : RecordResult}
    {log : List CompiledSigningProgram.VoteEffect} (run : runPrepareCast controls base = some (out, log))
    {i : RecordInput} (link : castInput controls base = some i) {v : OwnVote}
    (issued : (recordVote i).vote = some v) : voteEvent v ∈ out.vote.toList.map voteEvent := by
  rw [run_cast run link, issued]
  exact List.mem_singleton_self _

/-! ## 4. Derived constructors -/

/-- **`Step.own` for a fresh Prepare stretch**, from compiled-call results and observations
only: `try_prepare`'s calls, the `record_vote` input inside the stretch (`link`), its result,
the record before the call not holding the reservation, the stretch's event at index `m` of the
key's history, and the signature at `m`. -/
theorem _root_.Sumeragi.FormationReentry.Step.ownPrepare' {n : Nat} {B : Base C H} {x : Context C B.dom}
    (log : x.log = voteLog C H B.dom B.sigs) {s t : State} {controls : PrepareInput} {base : RecordInput}
    {me : Nat} {c : PrepareReservation.Vote}
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    {i : RecordInput} (link : castInput controls base = some i) {v : OwnVote}
    (issued : (recordVote i).vote = some v) (fresh : base.safety.bind (·.prepare) ≠ some c)
    (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
    (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
    (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
    (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
    {key m : Nat} (own : OwnKey B i key)
    (written : H.events key m = prepareEvent (base.safety.bind (·.prepare)) c)
    (signed : B.sigs key m = v.signature) : Step n x s t := by
  obtain ⟨ev, _⟩ := prepare_written calls link issued fresh
  exact FormationReentry.Step.own' log i v issued record recorded signer keepsSigner domain height pool own
    (written.trans ev) signed

/-- `Call.insert` of a share the compiled `on_vote` passes to `pool_insert`. -/
theorem callRemote {n : Nat} {c : Committee} {d : Domain} {x : Context c d} {pool : VotePool.Pool}
    {agg : VotePool.Aggregate} {vote : Vote} {qc : VotePool.QC} (site : VotePool.Site)
    (raise : ReceivedQuorum.Raise) (core : ReceiveVote.Core)
    (inserted : CompiledOnVoteProgram.reachesInsert (CompiledPoolProgram.verifyVote x.config) core
      x.config.committee.length vote = true)
    (atHeight : core.height = d.height) (observed : CompiledOnVote.Observed x core vote)
    (reentered : VotePool.contagion n (put n pool vote) site vote = true →
      VotePool.sameHeight (raise (put n pool vote) site).2 site.height = true →
      VotePool.Custody n (raise (put n pool vote) site).1 (Counted x))
    (formed : (VotePool.insert n agg raise site pool vote).2 = some qc) : Call n x pool agg vote qc :=
  .insert site raise (CompiledOnVote.counted x core vote inserted atHeight observed) reentered formed

/-! ## 5. The derived `FormedQc` builder -/

/-- **The derived `FormedQc` builder**: `CompiledRules.FormedQc.mk`, whose `steps` premise is a
chain of derived steps (`CReentry`). -/
theorem _root_.Sumeragi.CompiledRules.FormedQc.ofCompiled {B : Base C H} {q : VotePool.QC}
    (x : Context C B.dom) (log : x.log = voteLog C H B.dom B.sigs)
    (origin : VoteOrigin.HonestOrigin C B.dom x.backend x.log x.reached)
    (start : State) (fresh : start.pool = VotePool.empty) (entered : start.site.height = B.dom.height)
    (s : State) (steps : CReentry C.members.length B x start s) (current : s.site.height = B.dom.height)
    (agg : VotePool.Aggregate) (vote : Vote) (call : Call C.members.length x s.pool agg vote q) : FormedQc B q :=
  .mk x log origin start fresh entered s steps current agg vote call

end Sumeragi.VotePoolShares
