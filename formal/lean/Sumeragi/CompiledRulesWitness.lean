import Sumeragi.CompiledSafety
import Sumeragi.VerifierContractsWitness
import Sumeragi.TmoEncoder

/-! # A four-validator instance of `CompiledRules.Compiled`

Four validators (`CompiledJustify.Example.C4`, keys 0–3, no faulty key, `q = 3`), height 5,
the verifier `VerifierContractsWitness.v0` and the backend `RouteOrigin.Witness.backend`
(which accepts exactly the valid aggregates `aggSign ks bytes`).

Every key's history is the stream of one compiled run (`run_witness`):

| index | event                | stretch                                                       |
|-------|----------------------|---------------------------------------------------------------|
| 0     | `.prepare 0 x`       | `try_prepare` at view 0 (`EStep.prepare`)                     |
| 1     | `.learn 0 x`         | `on_qc(rawQc, Wire)`, verified by `verify_qc_cached` (`EStep.learn`, `CRoute.wire`) |
| 2     | `.timeout 0 (some 0)`| `on_tick`'s `sign_timeout(0)`, carrying the lock at view 0 (`EStep.timeout`) |
| 3     | `.idle`              | `on_verified_tc(rawTc, true)`, entered from `check_justify` (`Ev.enteredCheckJustify`): `on_qc(tc.high_pqc, Tc)` keeps the lock (`EStep.verifiedTc`; `qcBound` derived by `TcRouteBound.verifiedTc_sound`) |
| 4     | `.idle`              | its `advance_to(1, true)`                                     |
| 5     | `.prepare 1 x`       | `try_prepare` at view 1 for the proposal accepted by `on_proposal` with `rawTc` as its justification, verified by the same `verify_tc_cached` call (`EStep.prepare`, `CAccepted.received`) |

The run starts from the **compiled fresh entry** (`Entry.fresh`): `select_keys` picks the
configured key 0 of committee `[0, 1, 2, 3]`, no record is due, and the compiled `take_restore`
returns none (`noneTaken`). The derived settings use
the derived logs; the explicit logs `log`/`tlog` only witness the two origin premises they
are used for (`routeOrigin_of`, `timeoutOrigin_of`). The derived `HonestMemberRules` and
`CompiledSafety.commitAgreement` are applied at the end.

Exercised: `Entry.fresh`; `EStep.prepare` (at views 0 and 1), `EStep.learn`, `EStep.timeout`,
`EStep.verifiedTc`; `Ev.cache` (with `ops = []`, and in the last section with a parent CommitQC
of height 4 and a verified QC of height 5), `Ev.stepQc` (at both heights), `Ev.routeWire`
(through a miss and through a hit), `Ev.enteredCheckJustify`; `CAccepted.received`. Not
exercised here: `Entry.restored` (`CompiledRulesRestoredWitness`), `Entry.general`;
`EStep.other`; `Ev.stepTc`, `Ev.enteredOnTc`, `Ev.enteredFormTc`, `Ev.routeTimeout`,
`Ev.routeTc`, `Ev.routeFormed`, `Ev.formedTc`, `Ev.reach*`, `Ev.pool*`, `Ev.lockStored`;
`CAccepted.own`, `CWrite`/`CHead`; `FormedQc`. The settings use the compiled `tmo_preimage`
(`Base` has no other encoder); neither timeout origin premise is vacuous: the receiver reached
a multi-aggregate verification (`treached`) and a single-signature verification (`vreachedT`)
over the compiled bytes of `a0`, and `verifyT` accepts the latter. Both premises hold because
the compiled encoder is injective. -/
namespace Sumeragi.CompiledRulesWitness

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledViewInvariantProgram
open CompiledRules
open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier VerifierContracts
open CompiledJustify (Tc TcSound QcSound Digests Sound)
open CompiledJustify.Example (C4)
open RouteOrigin.Witness (aggSign backend)
open VerifierContractsWitness (hash0 blockHash result v0 multiSign multi)
open TmoEncoderProgram (tmoBytes)
open SigningRefinement (View)

/-! ## The history -/

/-- The signed fields of the Prepare aggregate: height 5, view 0. -/
def fx : VotePreimage.Fields := ⟨.prepare, hash0, 0, hash0, 5, 0, blockHash, result⟩

/-- The value it certifies, and every key prepares. -/
def x : Value := (VoteAuthentication.project fx).value

def bhId : Nat := x.blockHash
def resultId : Nat := x.result

/-- Every key's events: a Prepare at view 0, the lock, a Timeout of view 0 carrying it, the
TC's two stretches, a Prepare at view 1. -/
def ev : Nat → Event
  | 0 => .prepare 0 x
  | 1 => .learn 0 x
  | 2 => .timeout 0 (some 0)
  | 5 => .prepare 1 x
  | _ => .idle

def H : History C4 := ⟨fun _ => ev⟩

/-! ## The settings -/

/-- Keys 0, 1, 2 signed `fx`; the bitmap `0b0000_0111`. -/
def rawQc : Qc := ⟨fx, [7], aggSign [0, 1, 2] (VotePreimage.encode fx)⟩

/-- The receiver reached aggregate verifications over `fx` only. -/
def reached : RouteOrigin.Reached := fun ks bytes sig =>
  sig = aggSign ks bytes ∧ bytes = VotePreimage.encode fx

/-- An explicit vote log: each key's signing of `fx` at index 0. Used only to discharge
`Base.origin` through `routeOrigin_of`. -/
def log : VoteAuthentication.Log := fun key t => if key < 4 ∧ t = 0 then some (fx, 0) else none

theorem logOrigin : RouteOrigin.HonestOrigin C4 (domain v0 5) backend log reached := by
  intro ks f sig _ seen _ key _ member _
  obtain ⟨_, same⟩ := seen
  obtain rfl := VotePreimage.encode_eq_iff.mp same
  have small : key < 4 := by
    simp only [C4, List.mem_cons, List.mem_nil_iff, or_false] at member
    omega
  exact ⟨0, 0, by simp [log, small]⟩

theorem logRecorded : VoteAuthentication.Recorded H (domain v0 5) log := by
  intro key t f sig logged _
  by_cases ht : key < 4 ∧ t = 0
  · simp only [log, ht, and_self, if_true, Option.some.injEq, Prod.mk.injEq] at logged
    obtain ⟨rfl, _⟩ := logged
    obtain ⟨_, rfl⟩ := ht
    rfl
  · simp [log, ht] at logged

/-- The timeout of the history: instance and context `hash0`, epoch 0, height 5, view 0,
carrying view 0. -/
def a0 : TmoArgs := ⟨hash0, 0, hash0, 5, 0, some 0⟩

/-- The group keys 0, 1, 2 signed the compiled `tmo_preimage` bytes of `a0`. -/
def groupsT : List (List Nat × List UInt8) := [([0, 1, 2], tmoBytes a0)]

/-- The multi-aggregate verification the receiver ran. -/
def treached : List (List Nat × List UInt8) → Nat → Prop := fun groups sig =>
  groups = groupsT ∧ sig = multiSign groupsT

/-- `Crypto::verify`: a committee key's signature 77 over the compiled bytes of `a0`. -/
def verifyT : CompiledFormTcProgram.Verify := fun pk m sig => decide (pk < 4) && m == tmoBytes a0 && sig == 77

/-- The single-signature verifications the receiver ran: over the bytes of `a0`. -/
def vreachedT : Nat → List UInt8 → Nat → Prop := fun _ m _ => m = tmoBytes a0

/-- An explicit timeout log: each key's timeout of view 0 with `hq = 0`, at index 2. -/
def tlog : Nat → Nat → Option (Nat × Option Nat) := fun _ s => if s = 2 then some (0, some 0) else none

/-- The premise holds because the compiled encoder is injective (`TmoEncoder.tmo_injective`):
only `a0` has `a0`'s bytes. -/
theorem tlogOrigin : TimeoutOrigin C4 v0 5 tmoBytes multi treached tlog := by
  intro groups sig seen _ ks a mem _ _ _ _ key _ _ _
  obtain ⟨rfl, _⟩ := seen
  simp only [groupsT, List.mem_cons, List.mem_nil_iff, or_false, Prod.mk.injEq] at mem
  obtain ⟨_, bytes⟩ := mem
  obtain rfl := TmoEncoder.tmo_injective bytes
  exact ⟨2, rfl⟩

theorem sigOrigin : CompiledFormTc.SignatureOrigin C4 v0 5 tmoBytes verifyT vreachedT tlog := by
  intro pk a sig seen _ _ _ _ _ _ _
  obtain rfl := TmoEncoder.tmo_injective seen
  exact ⟨2, rfl⟩

theorem tlogRecorded : ∀ p s w r, tlog p s = some (w, r) → C4.Honest p → ∃ s', H.events p s' = .timeout w r := by
  intro p s w r logged _
  by_cases hs : s = 2
  · subst hs
    simp only [tlog, ite_true, Option.some.injEq, Prod.mk.injEq] at logged
    obtain ⟨rfl, rfl⟩ := logged
    exact ⟨2, rfl⟩
  · simp [tlog, hs] at logged

/-- **The settings** (without `recorded`/`timeoutRecorded`). The three origin premises are
against the derived logs. -/
def B : Base C4 H where
  height := 5
  ctx := fun _ => v0
  members := fun _ => rfl
  bound := by decide
  agg := backend
  reached := reached
  sigs := fun _ _ => 0
  origin := routeOrigin_of _ logRecorded logOrigin
  multi := multi
  treached := treached
  timeoutOrigin := timeoutOrigin_of tlogRecorded tlogOrigin
  verify := verifyT
  vreached := vreachedT
  signatureOrigin := signatureOrigin_of tlogRecorded sigOrigin

/-- Digests of the runs' height 5 that never bind a sound and an unsound certificate together
and commit to the height. -/
noncomputable def D : Digests H := CompiledJustify.classicalDigests H 5

/-! ## The certificates -/

theorem ones_rawQc : (CertificateBitmap.ones rawQc.signers).mapM (fun i => v0.members[i]?) = some [0, 1, 2] := by
  decide

/-- The compiled `verify_qc` accepts the Prepare aggregate. -/
theorem qc_ok : verifyQc v0 backend rawQc = .ok () := by
  refine (verifyQc_ok_iff v0 backend rawQc).mpr ⟨rfl, rfl, rfl, by decide, [0, 1, 2], ones_rawQc, rfl, ?_⟩
  show (aggSign [0, 1, 2] (VotePreimage.encode fx) == aggSign [0, 1, 2] (VotePreimage.encode fx)) = true
  exact beq_self_eq_true _

theorem keysOf_rawQc : CompiledSignerKeys.keysOf v0.members rawQc.signers = some [0, 1, 2] := by
  rw [keysOf_eq, if_pos (by decide), ones_rawQc]

/-- Its aggregate verification was reached, over a preimage of height 5. -/
theorem seen_rawQc : Seen (reachedAt 5 reached) v0 rawQc := by
  intro ks look
  rw [keysOf_rawQc] at look
  cases look
  rw [qcPreimage_eq]
  simp only [rawQc]
  refine ⟨⟨rfl, rfl⟩, fun f same => ?_⟩
  obtain rfl := VotePreimage.encode_eq_iff.mp same
  rfl

/-- The QC is accepted under the derived QC setting. -/
theorem qc_accepts : Accepts B.ctx B.agg (reachedAt B.height B.reached) (toQC rawQc) :=
  ⟨rawQc, rfl, qc_ok, seen_rawQc⟩

/-- The TC: keys 0, 1, 2 at view 0, each reporting `hq = 0`, carrying `rawQc`. -/
def entries : List TcEntry := [⟨0, some 0⟩, ⟨1, some 0⟩, ⟨2, some 0⟩]

def rawTc : CompiledTcVerifierProgram.TimeoutCert :=
  ⟨hash0, 0, hash0, 5, 0, entries, multiSign groupsT, some rawQc⟩

theorem scan_rawTc : scan v0.members rawTc.view none [] rawTc.entries = .ok [(some 0, [0, 1, 2])] := by
  rfl

theorem groups_rawTc : tmoGroups tmoBytes rawTc [(some 0, [0, 1, 2])] = groupsT := by
  rfl

theorem highCheck_rawTc : highCheck v0 backend rawTc true = .ok () := by
  unfold highCheck
  have hm : maxHq rawTc.entries = some 0 := by rfl
  rw [hm]
  simp only [rawTc]
  rw [if_neg (by simp [rawQc, fx, epochEq]), if_neg (by simp [qc_ok, isOk])]

/-- The compiled `verify_tc` accepts the TC. -/
theorem tc_ok : verifyTcInner v0 backend multi tmoBytes rawTc true = .ok () := by
  unfold verifyTcInner
  rw [if_neg (by simp [rawTc, v0]), if_neg (by simp [rawTc, v0, epochEq]),
    if_neg (by decide), if_neg (by decide), scan_rawTc]
  simp only [highCheck_rawTc, groups_rawTc]
  simp [multi, rawTc]

/-- The canonical denotation of the TC. -/
noncomputable def tW : Tc := denote C4.members rawTc true

theorem den : Denotes C4.members rawTc tW := denote_denotes C4.unique (by decide) true

theorem seenTc : SeenTc (reachedAt 5 reached) treached tmoBytes v0 rawTc true := by
  refine ⟨fun g sc => ?_, fun _ qc hq => ?_⟩
  · rw [scan_rawTc] at sc
    cases sc
    rw [groups_rawTc]
    exact ⟨rfl, rfl⟩
  · simp only [rawTc, Option.some.injEq] at hq
    subst hq
    exact seen_rawQc

/-- The TC is accepted under the derived TC setting. -/
theorem tc_accepts : TcAccepts (qcSetting B) (tcSetting B) true tW := ⟨rawTc, rfl, den, tc_ok, seenTc⟩

theorem head_tW : tW.head = ⟨5, 0, true, some (toQC rawQc)⟩ := rfl

/-! ## The fresh entry -/

/-- The configured key: public key 0, anchored, no restore record. -/
def key0 : CompiledEnter.Key := ⟨0, true, 0, false, none⟩

def cfg : AppliedNotice.Config := ⟨⟨⟨0, 0⟩, 0, 0, 0, 0, 0⟩, [0, 1, 2, 3], 0⟩

/-- The receiver state left by height 4. -/
def prior : ReceivedQuorum.Receiver where
  config := ⟨0, 0, [0, 1, 2, 3], fun _ _ _ => false⟩
  core := { height := 4, view := 2, votes := VotePool.empty, myIndex := some 0, proxy := fun _ => 0,
            high := none, answered := fun _ _ => false, isLocal := fun _ => false }
  stage := 0
  tip := 4
  halted := false
  awaiting := false

def inputs : CompiledEnter.Inputs where
  prior := prior
  context := hash0
  probe := ⟨[key0], [], fun _ => none, none, fun _ _ _ _ => false⟩
  matchesTip := fun _ => false
  sameParent := true
  hasTopology := false
  currentHint := 0
  reconstructedHint := 0
  newProxy := fun _ => 0

theorem noneDue : CompiledEnter.dueRecords (CompiledEnter.pruneKeys inputs.keys 5) 5 = [] := by decide

/-- The compiled `take_restore` returns no record. -/
theorem noneTaken : (CompiledEnter.taken inputs cfg 5).2.2 = none := by decide

theorem selected_eq : CompiledEnter.selected inputs cfg 5 = (some ⟨0, 0, true⟩, some 0, false) := by decide

/-- A stale signer state of the previous height. -/
def σpre : Sig := ⟨none, some 4, some ⟨2, x⟩, {timeout := some (4, none)}⟩

def s₀ : VState := ⟨freshSig (some {}), 0⟩

theorem entry_state :
    (CompiledEnter.steps inputs cfg 5).foldl
      (SigningTraceEntry.entryWrite (CompiledEnter.selected inputs cfg 5).2.2
        (CompiledEnter.selected inputs cfg 5).2.1 0) σpre = s₀.sig := by
  rw [SigningTraceEntry.compiled_entry inputs cfg 5 0 σpre noneDue, selected_eq]
  rfl

/-- **The compiled fresh entry.** -/
theorem entry : Entry B D (fun _ => .idle) 0 s₀ := by
  have e := Entry.fresh (B := B) (D := D) inputs cfg 5 0 σpre noneTaken
  rw [entry_state] at e
  exact e

/-! ## The run -/

/-- `try_prepare` at view 0, for the proposal of `x`'s block at view 0. -/
def controls0 : PrepareInput := {Instance.prepareControls with proposal := some (0, bhId)}

def base0 : RecordInput := {uncheckedCommit with
  execution := fun _ => some (some 8)
  resultOf := fun _ => resultId
  signPrepare := fun _ _ _ _ => some 42}

def c0 : PrepareReservation.Vote := ⟨0, x⟩

def prepared0 : RecordResult × List VoteEffect := (runPrepareCast controls0 base0).getD (⟨none, [], none⟩, [])

def s1 : VState :=
  ⟨{s₀.sig with safety := prepared0.1.safety,
                mine := {s₀.sig.mine with prepare := prepared0.1.vote.or s₀.sig.mine.prepare}}, s₀.view⟩

/-- Index 0: the Prepare at view 0 (no evidence is needed at view 0). -/
theorem step0 : EStep B D s₀
    [(prepareEvent (s₀.sig.safety.bind (·.prepare)) c0, prepared0.1.vote.toList.map voteEvent)] s1 :=
  EStep.prepare s₀ controls0 base0 0 c0 prepared0.1 prepared0.2 rfl rfl rfl (by decide) rfl
    (fun z => (z rfl).elim)

/-- `on_qc(rawQc, Wire)` at height 5 with no lock: verified, stored. -/
def j0 : CompiledLearnProgram.QcIn :=
  ⟨.wire, toQC rawQc, false, 5, none, true, 0, true, false, true, 0, true, 0, false, true⟩

def lock0 : LockInput := toLock j0

def s2 : VState := ⟨learnSig lock0 s1.view s1.sig, learnNext lock0 s1.view⟩

/-- The certificate cache of the height, just reset by `enter_height`. -/
def cache0 : CompiledCertCacheProgram.Cache := CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8

theorem cache0_fresh : CCache B D cache0 := Ev.cache ⟨[], [], 0⟩ 8 [] (fun _ m => by cases m)

/-- `verify_qc_cached(rawQc)`: a miss, then the full `verify_qc`, which returned `Ok`. -/
noncomputable def qcCall : CompiledCertCacheProgram.QcCall :=
  ⟨true, 0, 0, true, D.digest (.qc (toQC rawQc)), true, true⟩

theorem qcCall_ok : (CompiledCertCacheProgram.verifyQcCached qcCall cache0).1 = j0.verified := by
  simp [CompiledCertCacheProgram.verifyQcCached, qcCall, cache0, CompiledCertCacheProgram.reset,
    CompiledCertCacheProgram.hit, j0]

/-- Index 1: the lock, with its `on_qc` call and the wire route as evidence. -/
theorem step1 : EStep B D s1 (learnSegs lock0 s1.view) s2 :=
  EStep.learn s1 lock0 rfl (by decide)
    (fun _ => ⟨j0, rfl, Ev.routeWire j0 rfl cache0 cache0_fresh qcCall rfl (fun _ => qc_accepts) qcCall_ok rfl⟩)

/-- `on_tick`'s `sign_timeout(0)`: no fence, no reservation, the lock at view 0. -/
def ti : TimeoutInput :=
  ⟨0, none, none, none, ⟨true, some (candOf (toQC rawQc))⟩, ⟨true, some (candOf (toQC rawQc))⟩, true, true⟩

def s3 : VState :=
  ⟨(timeoutRun ti (siteArg .onTick s2.view 0)).foldl (sigApply none) s2.sig,
   timeoutNext ti (siteArg .onTick s2.view 0) false s2.view⟩

/-- Index 2: the Timeout of view 0, carrying the lock. -/
theorem step2 : EStep B D s2
    [(timeoutSegEvent ti (siteArg .onTick s2.view 0), releasedOf (timeoutRun ti (siteArg .onTick s2.view 0)))] s3 :=
  EStep.timeout s2 .onTick 0 ti none false rfl rfl rfl rfl rfl (fun r h => by cases h; rfl)

/-- `on_verified_tc(rawTc)`'s `on_qc(tc.high_pqc, Tc)`: the lock is already at view 0. -/
def jTc : CompiledLearnProgram.QcIn := {j0 with via := .tc, lock := some (toQC rawQc)}

def lockTc : LockInput := toLock jTc

theorem keep_tc : lockExit lockTc = .keep := by decide

/-- The proposal for `x`'s block at view 1, justified by `rawTc`. -/
noncomputable def prop1 : CompiledJustifyProgram.ProposalIn :=
  ⟨1, some tW.head, bhId, true, false, 5, true, true, false, 1, none, none, none, none⟩

theorem prop1_eq : prop1 = ⟨1, some ⟨5, 0, true, some (toQC rawQc)⟩, bhId, true, false, 5, true, true, false, 1,
    none, none, none, none⟩ := rfl

def held1 : CompiledJustifyProgram.Held := ⟨1, bhId, some resultId⟩

theorem prop1_accepts : CompiledJustifyProgram.onProposalAccepts prop1 = some held1 := by
  rw [prop1_eq]
  decide

/-- `verify_tc_cached(rawTc)` in `check_justify`: a miss, then the full `verify_tc`. -/
noncomputable def tcCall : CompiledCertCacheProgram.TcCall :=
  ⟨false, 5, 5, 0, 0, D.digest (.tc tW), some (D.digest (.qc (toQC rawQc))), true, false⟩

theorem tcCall_ok : (CompiledCertCacheProgram.verifyTcCached tcCall cache0).1 = prop1.verified := by
  simp [CompiledCertCacheProgram.verifyTcCached, tcCall, cache0, CompiledCertCacheProgram.reset,
    CompiledCertCacheProgram.hit, CompiledCertCacheProgram.highCached, CompiledCertCacheProgram.contains, prop1]

theorem prop1_view : prop1.view ≠ 0 := by
  rw [prop1_eq]
  decide

theorem prop1_enters : CompiledJustifyProgram.justifyEnters prop1 = some tW.head := by
  have none : CompiledJustifyProgram.justifyDefect prop1.view prop1.justify prop1.height prop1.verified prop1.exclusion = none := by
    rw [prop1_eq]
    decide
  unfold CompiledJustifyProgram.justifyEnters
  rw [none]
  rfl

/-- **`on_verified_tc(rawTc, true)` was entered from `check_justify`**, after the same
`verify_tc_cached` call. -/
theorem entered1 : CEntered B D tW :=
  Ev.enteredCheckJustify tW prop1 prop1_enters prop1_view cache0 cache0_fresh tcCall rfl rfl (fun _ => tc_accepts)
    (fun h => by cases h) tcCall_ok rfl

/-- `on_verified_tc` reads `tc.view` and builds its `on_qc` input from `tc.high_pqc`. -/
theorem link1 : TcRouteBound.TcLink rawTc 0 (some lockTc) :=
  ⟨rfl, fun _ h => by cases h; exact ⟨rawQc, rfl, rfl⟩⟩

def s4 : VState := ⟨tcSig (some lockTc) 0 s3.view false s3.sig, tcView 0 s3.view false⟩

/-- Indices 3 and 4: the TC of view 0 keeps the lock and advances to view 1. Its view bound
(`qcBound`) is derived from the sound TC (`TcRouteBound.verifiedTc_sound`). -/
theorem step3 : EStep B D s3 (tcSegs (some lockTc) 0 s3.view false) s4 :=
  EStep.verifiedTc s3 0 (some lockTc) false rawTc tW den entered1 link1 (fun _ h => by cases h; rfl)
    (fun _ h => by cases h; rfl) (fun _ h st => by cases h; rw [keep_tc] at st; cases st) (by decide)
    (fun _ h st => by cases h; rw [keep_tc] at st; cases st)

/-- **The held proposal**, stored by `on_proposal` after the compiled `verify_tc`. -/
theorem accepted1 : CAccepted B D held1 :=
  CAccepted.received prop1_accepts tW rfl cache0 cache0_fresh tcCall rfl rfl (fun _ => tc_accepts)
    (fun h => by cases h) tcCall_ok rfl (by intro a h; cases h)

def controls1 : PrepareInput := {Instance.prepareControls with timeout := some 0, proposal := some (1, bhId)}

def base1 : RecordInput := {uncheckedCommit with
  data := ⟨.commit, 1, 2, 3, ⟨1, ⟨7, 11⟩⟩⟩
  safety := s4.sig.safety
  high := s4.sig.high
  execution := fun _ => some (some 8)
  resultOf := fun _ => resultId
  certified := CompiledJustifyProgram.certifiedResults (some held1) none
  signPrepare := fun _ _ _ _ => some 42}

def c1 : PrepareReservation.Vote := ⟨1, x⟩

def prepared1 : RecordResult × List VoteEffect := (runPrepareCast controls1 base1).getD (⟨none, [], none⟩, [])

def s5 : VState :=
  ⟨{s4.sig with safety := prepared1.1.safety,
                mine := {s4.sig.mine with prepare := prepared1.1.vote.or s4.sig.mine.prepare}}, s4.view⟩

/-- Index 5: the Prepare at view 1, with the held proposal as evidence. -/
theorem step4 : EStep B D s4
    [(prepareEvent (s4.sig.safety.bind (·.prepare)) c1, prepared1.1.vote.toList.map voteEvent)] s5 :=
  EStep.prepare s4 controls1 base1 0 c1 prepared1.1 prepared1.2 rfl rfl rfl (by decide) rfl
    (fun _ => ⟨held1, none, accepted1, rfl, rfl⟩)

/-- Beyond the last stretch, `extend` of a stream idle from `n` is idle. -/
theorem extend_idle : ∀ (segs : List (Event × List Event)) (h : Nat → Event) (n : Nat)
    (rel : List (Event × Nat)), (∀ t ≥ n, h t = .idle) →
    ∀ t ≥ (extend h n rel segs).2.1, (extend h n rel segs).1 t = .idle
  | [], _, _, _, idle => idle
  | (e, _) :: rest, h, n, _, _ => extend_idle rest (appendAt h n e) (n + 1) _ (fun t le => by
      simp only [appendAt]
      rw [if_neg (by omega), if_neg (by omega)])

/-- An evidenced trace from the idle base is idle beyond its last stretch. -/
theorem etrace_idle {C : Committee} {H : History C} {B : Base C H} {D : Digests H} {s₀ : VState}
    {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)}
    (tr : ETrace B D (fun _ => .idle) 0 s₀ h n s rel) : ∀ t ≥ n, h t = .idle := by
  induction tr with
  | start => exact fun _ _ => rfl
  | step _ _ ih => exact extend_idle _ _ _ _ ih

/-- **Every key's history is the stream of the compiled run** from the fresh entry. -/
theorem run_witness : Run B D ev := by
  have t1 := ETrace.step (ETrace.start (B := B) (D := D) (base := fun _ => .idle) (cut := 0) (s₀ := s₀)) step0
  have t2 := ETrace.step t1 step1
  have t3 := ETrace.step t2 step2
  have t4 := ETrace.step t3 step3
  have t5 := ETrace.step t4 step4
  refine ⟨_, _, _, entry, fun _ => ⟨_, _, _, _, t5, fun t _ => ?_⟩⟩
  match t with
  | 0 => decide
  | 1 => decide
  | 2 => decide
  | 3 => decide
  | 4 => decide
  | 5 => decide
  | k + 6 => exact etrace_idle t5 (k + 6) (by show 6 ≤ k + 6; omega)

/-! ## The compiled history and the safety corollaries -/

/-- **The compiled history**: every key (all four are honest) runs `run_witness`. -/
noncomputable def K : Compiled C4 H := ⟨B, D, fun _ _ => run_witness⟩

/-- The trace is not idle: a timeout carrying a lock, a learn and a Prepare at view 1. -/
theorem events : H.events 0 2 = .timeout 0 (some 0) ∧ H.events 0 1 = .learn 0 x ∧
    H.events 0 5 = .prepare 1 x := ⟨rfl, rfl, rfl⟩

/-- `signing`, derived. -/
theorem signing : ∀ p, C4.Honest p → Signer.Follows (H.events p) := (rules K).signing

/-- `learned`, derived, at the learn event: an honest-member PrepareQC for `x` at view 0. -/
theorem learned_x : HonestPrepareQC H 0 x := (rules K).learned 0 rfl 1 0 x rfl

/-- `justified`, derived, at the Prepare of view 1: an honest-member TC of view 0 whose high
QC (if any) carries `x`. -/
theorem justified_x : ∃ tc : HonestTimeoutCert H 0, ∀ u y, tc.high = some (u, y) → x = y :=
  by
    obtain ⟨tc, high⟩ := VerifierContracts.tc_sound (qcSetting B) (tcSetting B) tc_accepts
    refine ⟨tc, fun u y hy => ?_⟩
    rw [high] at hy
    exact (Prod.mk.inj (Option.some.inj hy)).2

theorem justified_event_x :
    ∃ tc : HonestTimeoutCert H 0, ∀ u y, tc.high = some (u, y) → x = y ∨ HonestOverride H 0 u y.blockHash :=
  (rules K).justified 0 rfl 5 0 x rfl

/-- **`CompiledSafety.commitAgreement` applied to the instance.** -/
theorem commit_agreement {v w : Nat} {a b : Value} (left : HonestCommitQC H v a) (right : HonestCommitQC H w b) :
    a = b :=
  CompiledSafety.commitAgreement K left right

/-! ## A cache entry of another height

`check_parent` (`proposal.rs:162`) runs `verify_qc_cached` on the parent CommitQC of each
proposal, which is of the height below. Here the cache of height 5 receives that call first
(the CommitQC `parentQc` of height 4, whose verifier result the evidence does not need), then
the full verification of `rawQc`, and then `on_qc(rawQc, Wire)` finds `rawQc` by a hit without
running the verifier. The hit is sound (`hit_sound`) and the lock it stores is an
honest-member PrepareQC (`hit_learned`). -/

/-- A CommitQC of height 4 (the parent of a proposal at height 5). -/
def parentQc : VotePool.QC := ⟨⟨.commit, 1, 0, 4, 0, ⟨7, 8⟩⟩, [0, 1, 2], 0⟩

theorem parent_other : (CompiledJustify.Cert.qc parentQc).height ≠ D.height := by decide

theorem raw_here : (CompiledJustify.Cert.qc (toQC rawQc)).height = D.height := by decide

/-- The two digests differ: the digest commits to the height (`Digests.commits`). -/
theorem digests_differ : D.digest (.qc (toQC rawQc)) ≠ D.digest (.qc parentQc) := fun same =>
  parent_other ((D.commits _ _ same.symm).trans raw_here)

/-- `check_parent`'s `verify_qc_cached(parent)`: a miss, then `verify_qc` under the configuration
of height 4, which returned `Ok`. -/
noncomputable def parentCall : CompiledCertCacheProgram.QcCall :=
  ⟨true, 0, 0, true, D.digest (.qc parentQc), true, true⟩

/-- **The parent's insertion is evidence without a verifier result** (`Ev.stepQc` at another
height). -/
theorem step_parent : CStep B D (.qc parentCall) :=
  Ev.stepQc parentQc parentCall rfl (fun _ same => absurd same parent_other)

theorem step_raw : CStep B D (.qc qcCall) :=
  Ev.stepQc (toQC rawQc) qcCall rfl (fun _ _ => qc_accepts)

noncomputable def opsP : List CompiledCertCacheProgram.Op := [.qc parentCall, .qc qcCall]

/-- The cache after `enter_height`'s reset, the parent's call and `rawQc`'s verification. -/
noncomputable def cacheP : CompiledCertCacheProgram.Cache :=
  CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8) opsP

theorem cacheP_set : cacheP.set = [D.digest (.qc (toQC rawQc)), D.digest (.qc parentQc)] := by
  simp [cacheP, opsP, CompiledCertCacheProgram.run, CompiledCertCacheProgram.Op.apply,
    CompiledCertCacheProgram.verifyQcCached, parentCall, qcCall, CompiledCertCacheProgram.reset,
    CompiledCertCacheProgram.hit, CompiledCertCacheProgram.insert, CompiledCertCacheProgram.setInsert,
    digests_differ]

/-- **The cache holds the parent CommitQC of height 4.** -/
theorem parent_cached : D.digest (.qc parentQc) ∈ cacheP.set := by
  rw [cacheP_set]
  simp

theorem cacheP_evidence : CCache B D cacheP :=
  Ev.cache ⟨[], [], 0⟩ 8 opsP (fun o m => by
    simp only [opsP, List.mem_cons, List.mem_nil_iff, or_false] at m
    rcases m with rfl | rfl
    · exact step_parent
    · exact step_raw)

/-- `on_qc(rawQc, Wire)`'s `verify_qc_cached(rawQc)` on that cache: a hit; the verifier is not
run (`verified = false`). -/
noncomputable def hitCall : CompiledCertCacheProgram.QcCall :=
  ⟨true, 0, 0, true, D.digest (.qc (toQC rawQc)), true, false⟩

theorem hitCall_ok : (CompiledCertCacheProgram.verifyQcCached hitCall cacheP).1 = j0.verified := by
  simp [CompiledCertCacheProgram.verifyQcCached, hitCall, CompiledCertCacheProgram.hit, cacheP_set, j0]

/-- The wire route through the hit. -/
theorem route_hit : CRoute B D j0 :=
  Ev.routeWire j0 rfl cacheP cacheP_evidence hitCall rfl (fun h => by cases h) hitCall_ok rfl

/-- **The hit is sound** although the cache holds a certificate of another height. -/
theorem hit_sound : QcSound H (toQC rawQc) :=
  CompiledJustify.verifyQc_sound (Q := qcOf B) cacheP_evidence.covered rfl (fun h => by cases h) raw_here
    (hitCall_ok.trans rfl)

theorem j0_changed : (CompiledLearnProgram.onQc j0).lock ≠ j0.lock := by decide

/-- **The lock the hit stores is an honest-member PrepareQC** (`CompiledJustify.learned` on the
route). -/
theorem hit_learned : HonestPrepareQC H 0 x :=
  CompiledJustify.learned route_hit.route j0_changed

end Sumeragi.CompiledRulesWitness
