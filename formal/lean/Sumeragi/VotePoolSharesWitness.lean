import Sumeragi.VotePoolShares
import Sumeragi.CompiledRulesWitness

/-! # A four-validator receiver forms a PrepareQC from its own share and two remote shares

The committee, history and settings are `CompiledRulesWitness`'s (`C4`, keys 0–3, `q = 3`,
height 5, every key's history begins with `.prepare 0 x`, `B.sigs = fun _ _ => 0`). Receiver
key 0 runs:

| step | call                                   | derived step                          |
|------|----------------------------------------|---------------------------------------|
| 1    | `try_prepare` at view 0 → `record_vote` (signature 0) → `cast_vote`'s `pool_insert` | `CStep.ownPrepare`; the stretch is `EStep.prepare` from the compiled fresh entry and writes `.prepare 0 x` at index 0 (`written`) |
| 2    | `on_vote(v1)` (key 1) → `pool_insert`   | `CStep.remote` (`CompiledOnVote.remote`) |
| 3    | `on_vote(v2)` (key 2) → `pool_insert`, which forms the QC | `callRemote` (`Call.insert`) |

`CompiledRules.FormedQc.ofCompiled` builds the `FormedQc` and `FormedQc.sound` gives
`QcSound H qcW`. The receiver's verifier accepts exactly signature `key + 100` over `fx`'s bytes
(`backendW`); the reached verifications are those (`reachedW`); the single-signature origin
premise against the derived log comes from an explicit log (`voteOrigin_of`).

Also here: `Released` holds for the own vote (`released_own`); the commit-phase refutation of
`RetainedLogged` (`commit_refuted`, `commit_fresh`, `commit_kept'`), and the theorem
`retained_commit_refuted` instantiated at the derived log (`commit_refuted_voteLog`); and
`FreshLogged` of an untrimmed call failing although `Step.own'` applies (`fresh_overstrong`,
`stepTwo`); a Prepare cache hit as `CStep.ownPrepareHit` with `RetainedSignature` satisfied
(`stepHit`). -/
namespace Sumeragi.VotePoolSharesWitness

open CompiledSigningProgram (RecordInput RecordImage OwnVote recordVote retained PrepareInput prepareStep)
open CompiledSigning (runPrepareCast prepareFromRecord appendAt)
open CompiledSigningTrace (voteEvent prepareEvent)
open CompiledViewInvariant (VState)
open CompiledRules (Base Entry ETrace EStep voteLog FormedQc voteOrigin_of)
open FormationReentry (Context State Call ownShare dataFields Logged RetainedLogged FreshLogged RetainedLogged'
  retainedLogged'_commit)
open VotePoolShares
open VotePool (Vote put)
open CompiledRulesWitness (fx x H B D s₀ entry controls0 c0 base0 log logRecorded)
open CompiledJustify.Example (C4)
open CompiledJustify (QcSound)

/-! ## 1. The receiver's own Prepare -/

/-- The signed fields: `fx` (height 5, view 0, the value `x`). -/
abbrev F : VotePool.Fields := VoteAuthentication.project fx

/-- The `record_vote` input base of `try_prepare` at view 0: `CompiledRulesWitness.base0` with
vote data in the domain of the runs and a Prepare signer that returns signature 0. -/
def baseOwn : RecordInput := {base0 with
  data := ⟨.commit, F.instanceId, F.epoch, F.height, ⟨F.view, F.value⟩⟩
  signPrepare := fun _ _ _ _ => some 0}

theorem calls0 : (prepareStep (prepareFromRecord controls0 baseOwn)).calls = [.persist, .cast 0 c0] := by
  decide

/-- The input of the `record_vote` call inside the stretch. -/
def iOwn : RecordInput :=
  {baseOwn with
    data := {baseOwn.data with phase := .prepare, candidate := c0}
    safety := (CompiledSigningProgram.persistImage baseOwn.high baseOwn.highTc (some
      {({} : RecordImage) with
        prepare := (prepareStep (prepareFromRecord controls0 baseOwn)).previous
        signature := (prepareStep (prepareFromRecord controls0 baseOwn)).cached})).1}

/-- [obs] link: `iOwn` is the input of the stretch's `record_vote` call. -/
theorem link0 : castInput controls0 baseOwn = some iOwn := castInput_eq calls0 rfl

/-- The issued vote. -/
def vOwn : OwnVote := ⟨iOwn.data, 0, 0⟩

theorem issued0 : (recordVote iOwn).vote = some vOwn := by decide

theorem fresh0 : baseOwn.safety.bind (·.prepare) ≠ some c0 := by decide

theorem domain0 : iOwn.data.instanceId = B.dom.instanceId ∧ iOwn.data.epoch = B.dom.epoch ∧
    iOwn.data.height = B.dom.height := ⟨rfl, rfl, rfl⟩

theorem own0 : OwnKey B iOwn 0 := ⟨rfl, rfl, ⟨fx, rfl⟩⟩

/-- The stretch's result. -/
def prepared : CompiledSigningProgram.RecordResult × List CompiledSigningProgram.VoteEffect :=
  (runPrepareCast controls0 baseOwn).getD (⟨none, [], none⟩, [])

theorem run0 : runPrepareCast controls0 baseOwn = some prepared := rfl

def s1 : VState :=
  ⟨{s₀.sig with safety := prepared.1.safety,
                mine := {s₀.sig.mine with prepare := prepared.1.vote.or s₀.sig.mine.prepare}}, s₀.view⟩

/-- The receiver's Prepare stretch at index 0 (no evidence is needed at view 0). -/
theorem step0 : EStep B D s₀
    [(prepareEvent (s₀.sig.safety.bind (·.prepare)) c0, prepared.1.vote.toList.map voteEvent)] s1 :=
  EStep.prepare s₀ controls0 baseOwn 0 c0 prepared.1 prepared.2 rfl rfl rfl calls0 run0
    (fun z => (z rfl).elim)

/-- The extended stream agrees with key 0's history at index 0. -/
theorem agree0 : ∀ t ≤ 0, appendAt (fun _ => .idle) 0 (prepareEvent (s₀.sig.safety.bind (·.prepare)) c0) t =
    H.events 0 t := by
  intro t le
  obtain rfl : t = 0 := by omega
  decide

/-- **[derived] The stretch writes its event at index 0 of key 0's history.** -/
theorem written0 : H.events 0 0 = prepareEvent (baseOwn.safety.bind (·.prepare)) c0 :=
  written_event agree0

theorem ev0 : H.events 0 0 = voteEvent vOwn :=
  written0.trans (prepare_written calls0 link0 issued0 fresh0).1

/-- `Released` is satisfiable: the run releases the own vote at index 0. -/
theorem released_own : Released B D 0 vOwn 0 :=
  released_last entry .start step0 (prepare_releases run0 link0 issued0) agree0

/-! ## 2. The receiver -/

/-- The receiver's verifier backend: signature `key + 100` over `fx`'s bytes. -/
def backendW : VoteAuthentication.Backend := fun key bytes sig =>
  decide (bytes = VotePreimage.encode fx ∧ sig = key + 100)

/-- The single-signature verifications the receiver reached. -/
def reachedW : VoteOrigin.Reached := fun key bytes sig => bytes = VotePreimage.encode fx ∧ sig = key + 100

/-- The receiver's context: its configuration, verifier, the derived log, the reached events. -/
noncomputable def xw : Context C4 B.dom where
  config := ⟨F.instanceId, F.epoch, C4.members, VoteAuthentication.verify backendW⟩
  members := rfl
  instanceId := rfl
  epoch := rfl
  backend := backendW
  usesBackend := rfl
  log := voteLog C4 H B.dom B.sigs
  reached := reachedW

theorem logOriginW : VoteOrigin.HonestOrigin C4 B.dom backendW log reachedW := by
  intro key f sig member _ _ seen _
  obtain ⟨same, _⟩ := seen
  obtain rfl := VotePreimage.encode_eq_iff.mp same
  have small : key < 4 := by
    simp only [C4, List.mem_cons, List.mem_nil_iff, or_false] at member
    omega
  exact ⟨0, 0, by simp [log, small]⟩

/-- [crypto] premise of `FormedQc`, here proved: against the derived log. -/
theorem originW : VoteOrigin.HonestOrigin C4 B.dom xw.backend xw.log xw.reached :=
  voteOrigin_of B.sigs logRecorded logOriginW

/-! ## 3. The pool states and the two remote shares -/

def site0 : VotePool.Site := ⟨5, 0, 2, some 0, 0, none, false, false⟩

def st0 : State := ⟨VotePool.empty, site0, some 0, iOwn.safety⟩
def st1 : State := ⟨put 4 VotePool.empty (ownShare vOwn), site0, some 0, (recordVote iOwn).safety⟩

def v1 : Vote := ⟨F, 1, 101⟩
def v2 : Vote := ⟨F, 2, 102⟩

def st2 : State := ⟨put 4 st1.pool v1, site0, some 0, (recordVote iOwn).safety⟩

def coreAt (p : VotePool.Pool) : ReceiveVote.Core :=
  ⟨5, 0, p, some 0, fun _ => 0, none, fun _ _ => false, fun _ => false⟩

theorem verifies {k : Nat} (small : k < 4) : CompiledPoolProgram.verifyVote xw.config ⟨F, k, k + 100⟩ = true := by
  rw [CompiledPool.verifyVote_eq, ReceiveVote.verify_iff]
  refine ⟨rfl, rfl, k, ?_, ?_⟩
  · show C4.members[k]? = some k
    match k, small with
    | 0, _ => rfl
    | 1, _ => rfl
    | 2, _ => rfl
    | 3, _ => rfl
  · show VoteAuthentication.verify backendW k (VoteAuthentication.project fx) (k + 100) = true
    rw [VoteAuthentication.verify_project]
    exact decide_eq_true ⟨rfl, rfl⟩

theorem observes (p : VotePool.Pool) {k : Nat} : CompiledOnVote.Observed xw (coreAt p) ⟨F, k, k + 100⟩ := by
  intro _ _ _ pk slot f same
  have hk : pk = k := by
    have mem := List.getElem?_eq_some_iff.mp slot
    obtain ⟨bound, eq⟩ := mem
    have : k < 4 := bound
    match k, this with
    | 0, _ => exact eq.symm
    | 1, _ => exact eq.symm
    | 2, _ => exact eq.symm
    | 3, _ => exact eq.symm
  subst hk
  obtain rfl := VoteAuthentication.project_injective same
  exact ⟨rfl, rfl⟩

theorem inserted1 : CompiledOnVoteProgram.reachesInsert (CompiledPoolProgram.verifyVote xw.config) (coreAt st1.pool)
    xw.config.committee.length v1 = true :=
  CompiledOnVote.insert_of_verify (by decide) (verifies (k := 1) (by decide)) (by decide)

theorem inserted2 : CompiledOnVoteProgram.reachesInsert (CompiledPoolProgram.verifyVote xw.config) (coreAt st2.pool)
    xw.config.committee.length v2 = true :=
  CompiledOnVote.insert_of_verify (by decide) (verifies (k := 2) (by decide)) (by decide)

/-! ## 4. The chain, the call and the formed QC -/

/-- Step 1: the receiver's own Prepare share. -/
theorem fresh0' : retained iOwn = none := by decide

theorem stepOwn : CStep C4.members.length B xw st0 st1 :=
  .ownPrepare iOwn vOwn issued0 rfl fresh0' rfl rfl rfl rfl domain0 rfl rfl own0 ev0 rfl

/-- Step 2: `on_vote(v1)`'s insert. -/
theorem stepRemote : CStep C4.members.length B xw st1 st2 :=
  .remote (coreAt st1.pool) v1 inserted1 rfl (observes st1.pool) rfl rfl rfl

theorem steps : CReentry C4.members.length B xw st0 st2 := .step stepOwn (.step stepRemote (.refl st2))

def aggW : VotePool.Aggregate := fun _ => some 7

/-- The stage callback: the stage is already 2, so `raise_stage(2)` returns at its guard. -/
def raiseW : ReceivedQuorum.Raise := fun p s => (p, s)

def qcW : VotePool.QC := ⟨F, [0, 1, 2], 7⟩

theorem formedW : (VotePool.insert C4.members.length aggW raiseW site0 st2.pool v2).2 = some qcW := by
  decide

/-- Step 3: `on_vote(v2)`'s insert forms the PrepareQC. -/
theorem callW : Call C4.members.length xw st2.pool aggW v2 qcW :=
  callRemote site0 raiseW (coreAt st2.pool) inserted2 rfl (observes st2.pool)
    (fun spread => absurd spread (by decide)) formedW

/-- **The derived `FormedQc`.** -/
theorem formed : FormedQc B qcW :=
  CompiledRules.FormedQc.ofCompiled xw rfl originW st0 rfl rfl st2 steps rfl aggW v2 callW

/-- **`QcSound` of the locally formed PrepareQC.** -/
theorem sound : QcSound H qcW := formed.sound

theorem qcW_shape : qcW.fields.kind = .prepare ∧ qcW.signers = [0, 1, 2] := ⟨rfl, rfl⟩

/-! ## 5. A Commit cast and `RetainedLogged` -/

/-- A Commit call of the same candidate, whose record retains the Prepare signature 0; the
Commit signer returns 9. -/
def iCommit : RecordInput :=
  {iOwn with
    data := {iOwn.data with phase := .commit}
    safety := some {prepare := some c0, signature := some 0}
    signCommit := fun _ _ => some 9}

def vCommit : OwnVote := ⟨iCommit.data, 0, 9⟩

theorem commit_issued : (recordVote iCommit).vote = some vCommit := by decide

theorem commit_retains : retained iCommit = some 0 := by decide

/-- The Commit signing of `fx`'s fields with signature 9, at index 1 of key 0. -/
def fc : VotePreimage.Fields := {fx with kind := .commit}

/-- A context whose log has exactly that signing. -/
noncomputable def xc : Context C4 B.dom :=
  {xw with log := fun key t => if key = 0 ∧ t = 1 then some (fc, 9) else none}

theorem commit_logged : Logged xc iCommit.memberIndex.toNat (dataFields iCommit.data) 9 :=
  ⟨0, rfl, 1, fc, by simp [xc], rfl⟩

/-- The trimmed Commit call satisfies `FreshLogged`. -/
theorem commit_fresh : FreshLogged xc (trim iCommit vCommit) := fresh_trim xc iCommit vCommit commit_logged

/-- **`RetainedLogged` fails** for the Commit call: the Prepare signature 0 is not a signing of
the Commit fields. -/
theorem commit_refuted : ¬ RetainedLogged xc iCommit := by
  intro kept
  obtain ⟨_, _, t, f, logged, _⟩ := kept 0 commit_retains
  simp only [xc] at logged
  split at logged
  · simp only [Option.some.injEq, Prod.mk.injEq] at logged
    exact absurd logged.2 (by decide)
  · cases logged

/-- The proposed `RetainedLogged'` holds for it. -/
theorem commit_kept' : RetainedLogged' xc iCommit := retainedLogged'_commit xc rfl

theorem ev_ne_commit (u : Nat) : CompiledRulesWitness.ev u ≠ .commit 0 x := by
  unfold CompiledRulesWitness.ev
  split <;> intro h <;> cases h

/-- `retained_commit_refuted` at the derived log (here no Commit event exists at all). -/
theorem commit_refuted_voteLog : ¬ RetainedLogged xw iCommit :=
  retained_commit_refuted xw rfl iCommit commit_retains (fun _ u ev => absurd ev (ev_ne_commit u))

/-! ## 6. `FreshLogged` of the untrimmed call is not derivable -/

/-- The same Prepare call, whose signer would have returned 5 under the other execution flag
(`certified` is empty, so `record_vote` asks only with flag `false`). -/
def iTwo : RecordInput := {iOwn with signPrepare := fun _ _ b _ => if b then some 5 else some 0}

theorem two_issued : (recordVote iTwo).vote = some vOwn := by decide

/-- `FreshLogged` quantifies over the answer to a question `record_vote` never asks: it fails
for `iTwo`, although the issued vote is logged (`ev0`) and `Step.own'` applies (`stepTwo`). -/
theorem fresh_overstrong : ¬ FreshLogged xw iTwo := by
  intro fresh
  obtain ⟨_, _, t, f, logged, _⟩ := fresh.1 true 5 rfl
  obtain ⟨_, _, _, signed⟩ := CompiledRules.voteLog_some logged
  have five : (5 : Nat) = 0 := signed
  exact absurd five (by decide)

theorem stepTwo : CStep C4.members.length B xw st0 st1 :=
  .ownPrepare iTwo vOwn two_issued rfl (by decide) rfl
    (by rw [show recordVote iTwo = recordVote iOwn by decide]; rfl) rfl rfl
    domain0 rfl rfl (⟨rfl, rfl, ⟨fx, rfl⟩⟩ : OwnKey B iTwo 0) ev0 rfl

/-! ## 7. A Prepare cache hit -/

/-- The same Prepare call on a record that already holds the reservation `c0` with signature 0:
`record_vote` returns the retained signature. -/
def iHit : RecordInput := {iOwn with safety := some {prepare := some c0, signature := some 0}}

theorem hit_issued : (recordVote iHit).vote = some vOwn := by decide

theorem hit_retained : retained iHit = some vOwn.signature := by decide

def stHit0 : State := {st0 with record := iHit.safety}
def stHit1 : State := {st1 with record := (recordVote iHit).safety}

/-- **[rust] `RetainedSignature`, here satisfied**: the retained signature 0 is the one returned at
index 0 of key 0's history (`B.sigs = fun _ _ => 0`), where the reservation's event is
(`ev0`). -/
theorem retainedSig0 : RetainedSignature B 0 0 vOwn.signature := rfl

/-- **`CStep.ownPrepareHit`**: the cache hit's own share, with its event and the named premise. -/
theorem stepHit : CStep C4.members.length B xw stHit0 stHit1 :=
  .ownPrepareHit iHit vOwn hit_issued rfl hit_retained rfl rfl rfl rfl domain0 rfl rfl
    (⟨rfl, rfl, ⟨fx, rfl⟩⟩ : OwnKey B iHit 0) ev0 retainedSig0

end Sumeragi.VotePoolSharesWitness
