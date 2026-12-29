import Sumeragi.CompiledViewInvariant
import Sumeragi.OwnProposalJustified
import Sumeragi.CompiledFormTc
import Sumeragi.FormationReentry
import Sumeragi.RestartSigning
import Sumeragi.OwnProposalGate
import Sumeragi.RestoredViewInvariant
import Sumeragi.TcRouteBound
import Sumeragi.RestoredRecordRules
import Sumeragi.TmoEncoderProgram
import Sumeragi.EntryCasesCore
import Sumeragi.CompiledOnVote

/-! # `HonestMemberRules` from the compiled results

Every top-level safety theorem takes `rules : HonestMemberRules H` (`HonestSafety.lean`).
This module derives it from the compiled packages: `rules : Compiled C H → HonestMemberRules H`.

## Staging

`VerifierContracts.QcSetting` has a field `recorded` and `TcSetting` a field
`timeoutRecorded`. Neither is assumed here. The definition is staged:

1. **Logs from the runs** (`voteLog`, `timeoutLog`). An honest key's log entry at index `t`
   is the vote (or timeout) whose event its history has at `t`: log index = history index,
   as `VoteAuthentication.Recorded` indexes. `H.events p` is the stream of `p`'s compiled run
   (item 2), so this is the event the run wrote at `t`. Faulty keys log nothing.
2. **`Base`**: the settings without `recorded`/`timeoutRecorded`, with the three
   cryptographic premises stated against the derived logs.
3. **The derived fields** `voteLog_recorded` and `timeoutLog_recorded` (theorems), and the
   settings `qcSetting B`, `tcSetting B` built from them.
4. **Evidence and runs** (`CRoute`, `CAccepted`, `EStep`, `ETrace`, `Run`) over `qcSetting B`
   and `tcSetting B`, and `Compiled`.

## The derived logs and the cryptographic premises

`voteLog_largest`: every log `L` that satisfies `Recorded H d L` is contained in `voteLog`
at domain `d`, so `RouteOrigin.HonestOrigin` (and `VoteOrigin.HonestOrigin`) against any
such log implies it against `voteLog` (`routeOrigin_of`, `voteOrigin_of`); the same for
`TimeoutOrigin` and `CompiledFormTc.SignatureOrigin` against `timeoutLog`
(`timeoutOrigin_of`, `signatureOrigin_of`). The premise against the derived log is
therefore the weakest form consistent with `Recorded`, and no stronger than the one against
an exact log of compiled signing calls. Within one domain the signed fields of a vote are
determined by its event (`fields_unique`), so the derived log has one entry per vote event.

## Compiled replacements of the `HonestMemberRules`-kind fields

The existing statements carry fields that already say "this certificate is sound":
`Covered (Good D) c`, `Step.formedQc.formed : QcSound`, `Step.formedTc.formed : TcSound`,
`Route.tc.sound`, `Route.formed.formed`, `Stored.formTc.formed`, `Sent (SoundHead H)`. They
are replaced by:

* `Ev` (one inductive indexed by `Goal`, because the pieces refer to one another): the cache
  is `run (reset c₀ cap) ops` with every operation an observation of `verify_qc`/`verify_tc`
  returning `Ok` (for a certificate of the runs' height `D.height`; one of another height, such
  as `check_parent`'s parent CommitQC, needs no verifier result), a `FormedQc`, a formed TC,
  `restore_round`'s insertions (`stepRestore`, including the record's parent CommitQC of the
  height below), or a lookup (`CCache.covered` by `CompiledJustify.covered_height`);
  `CEntered`, `CRoute` with compiled caches; a formed TC (`FormedTc`) by
  `CompiledTimeoutPool.formedReach` over a compiled pool derivation (`CReach`, package
  `pooled`: `CompiledFormTc.Pooled` is not an invariant of the pool writers); the pool steps with pooled's premises except that the lock
  soundness and kind (`received.lockSound`, the kind and soundness parts of `own.lockOk`) are
  evidence that the lock was stored by a routed `on_qc` call or restored from a record
  (`CLock.sound`, `CLock.kind`), and a reservation's `RecordCarried` is evidence that the
  record timeout was restored or written by an earlier `sign_timeout` (`CRecorded`).
  `Ev.sound` is one induction.
* **Restored records** (`RecordIn`, package `record`): a record `restore_round` received is
  the `Ok` value of the compiled `SafetyRecord::decode` on which the compiled
  `record_matches_tip` returned `true`. `RestoredRecordRules` turns it, with the
  per-certificate verifier observations `QcBridge`/`TcBridge`, into the restored pool step
  (`poolRestored`), a reservation (`recordedRestored`), a lock (`lockRestored`), the cache
  insertions (`stepRestore`), the `high_tc` write (`CWrite.restore`) and the resend rule
  (`CAccepted.resendRestored` and `CAccepted.restoredFresh`).
* `FormedQc`: a `FormationReentry` formation call, with the log `voteLog`; `recorded` is
  `voteLog_recorded` and pool custody at the call is `FormationReentry.Reentry.inv` along a
  chain of reducer steps from the fresh pool of `enter_height`.
* `CWrites`: the `Core.high_tc` writers; `CHead`: a TC head read from a value of
  `Core.high_tc` reached from `None` by those writes; `CAccepted`:
  `OwnProposalGate.AcceptedDerived` with `SentDerived (CHead B D)` (`gate` and `keyed`
  derived by package `leader` part 2), or a resend of a restored proposal.
* `EStep.verifiedTc` has no `qcBound`: it is derived from the entered (hence sound) TC and
  `TcRouteBound.TcLink` by `TcRouteBound.verifiedTc_sound` (package `pooled`).

## The two programs of `on_qc`

`toLock` projects a `CompiledLearnProgram.QcIn` to the `CompiledSigningTraceProgram.LockInput`
of the same call. `toLock_store_iff`, `toLock_changed`: `lockExit (toLock j) = .store` iff the
compiled `onQc j` changes the lock; `toLock_high`: the stored candidate is `j.qc`'s view and
value. The programs agree on every input.

## Runs

`EStep` is `CompiledViewInvariant.VStep` with evidence: a learn stretch carries the `QcIn`
and a `CRoute` of its `on_qc` call (when it stores); a Prepare stretch at a view above zero
carries the held proposal and its `CAccepted`. `ETrace.vtrace` forgets the evidence.
`ETrace.evidenced` recovers the evidence from an event index. `Run` is prefix-closed: for
every `N` there is an `ETrace` from one entry whose stream agrees with the history below `N`.
`Signer.Follows` and the two certificate rules only read finite prefixes, so nothing needs a
single infinite trace, and a finite run is the case where the history is idle after it.

Entries (`Entry`, `Entry.sound`):
* `fresh`: a compiled entry whose `take_restore` returned no record (premise
  `(taken i c t).2.2 = none` only; it covers no record due, a halting entry and an unclaimed
  record, `EntryCases.cases`).
* `restored`: the compiled restored entry of `RestoredViewInvariant.entered_restored_follows`
  after a crash of a pre-crash run that is itself a compiled run from an `Entry` (so restarts
  nest). The record is the one the compiled `take_restore` returned, naming a decoded record
  (`EntryCases.Slot`, [P]) whose tip check is the compiled `record_matches_tip` ([obs]);
  `restore_round` reads it through `EntryCases.recOf` with the signals of the compiled entry
  (`EntryCases.entrySignals`), so the record check, the signer and the entered view are
  derived. The events below the cut are the pre-crash run's (`lost raw d`); `learned` and
  `justified` for them use the pre-crash run's own evidence, recursively, and nothing else.
  `Signer.Follows raw` is derived the same way.
* `general`: the entry of `follows'` (`Signer.Follows base`, `Matches`, `Inv`) together with
  `Evidenced B D base`, for an entry not yet compiled. -/
namespace Sumeragi.CompiledRules

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant
open CompiledJustify (Tc TcSound QcSound Digests Good Route)
open CompiledJustifyProgram (ProposalIn Held TcHead onProposalAccepts justifyEnters certifiedResults accept)
open CompiledLearnProgram (QcIn Via TcIn TimeoutIn onQc onTcEnters timeoutQc newerTc onQcGuard raises)
open CompiledCertCacheProgram (Cache QcCall TcCall FormTcCall Op run reset verifyQcCached verifyTcCached)
open CompiledCertCache (Covered)
open OwnProposalJustified (Stored Write Writes SoundHead Accepted)
open CompiledOwnProposalProgram (SendIn sendProposal)
open CompiledOwnProposal (Sent Rule)
open OwnProposalGate (SentDerived AcceptedDerived)
open VerifierContracts (QcSetting TcSetting qcContract tcContract Accepts TcAccepts TimeoutOrigin)
open VoteAuthentication (project Log Recorded)
open VotePoolAgreement (Domain event)
open VotePool (QC)
open SigningRefinement (View)
open CompiledVerifier (toQC)
open CompiledRecordCheck (SafetyRecord RecordedTimeout toRestore)
open RestoredRecordRules (QcBridge TcBridge)

variable {C : Committee} {H : History C}

/-! ## 1. Signing logs derived from the histories -/

/-- **The vote signing log of the runs.** The entry of an honest key at index `t` is the
vote of domain `d` whose event its history has at `t`, with the signature `sigs key t` that
signing returned; faulty keys log nothing. -/
noncomputable def voteLog (C : Committee) (H : History C) (d : Domain) (sigs : Nat → Nat → Nat) : Log :=
  fun key t => @dite _ (C.Honest key ∧ ∃ f, d.matches (project f) ∧ event (project f) = H.events key t)
    (Classical.propDecidable _) (fun hc => some (Classical.choose hc.2, sigs key t)) (fun _ => none)

theorem voteLog_some {d : Domain} {sigs : Nat → Nat → Nat} {key t : Nat} {f : VotePreimage.Fields}
    {sig : Nat} (logged : voteLog C H d sigs key t = some (f, sig)) :
    C.Honest key ∧ d.matches (project f) ∧ event (project f) = H.events key t ∧ sig = sigs key t := by
  unfold voteLog at logged
  by_cases hc : C.Honest key ∧ ∃ f, d.matches (project f) ∧ event (project f) = H.events key t
  · rw [@dif_pos _ (Classical.propDecidable _) hc] at logged
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj logged)
    exact ⟨hc.1, (Classical.choose_spec hc.2).1, (Classical.choose_spec hc.2).2, rfl⟩
  · rw [@dif_neg _ (Classical.propDecidable _) hc] at logged
    cases logged

/-- **`QcSetting.recorded`, derived** (at every domain `d'`). -/
theorem voteLog_recorded (d d' : Domain) (sigs : Nat → Nat → Nat) : Recorded H d' (voteLog C H d sigs) :=
  fun _ _ _ _ logged _ => (voteLog_some logged).2.2.1.symm

/-- Within one domain the signed fields of a vote are determined by its event. -/
theorem fields_unique {d : Domain} {a b : VotePreimage.Fields} (ha : d.matches (project a))
    (hb : d.matches (project b)) (e : event (project a) = event (project b)) : a = b := by
  apply VoteAuthentication.project_injective
  obtain ⟨ia, ea, ha'⟩ := ha
  obtain ⟨ib, eb, hb'⟩ := hb
  have hk : (project a).kind = (project b).kind ∧ (project a).view = (project b).view ∧
      (project a).value = (project b).value := by
    unfold event at e
    cases hka : (project a).kind <;> cases hkb : (project b).kind <;> simp only [hka, hkb] at e
    · injection e with h1 h2
      exact ⟨rfl, UInt64.toNat_inj.mp h1, h2⟩
    · cases e
    · cases e
    · injection e with h1 h2
      exact ⟨rfl, UInt64.toNat_inj.mp h1, h2⟩
  exact VotePool.Fields.ext hk.1 (ia.trans ib.symm) (ea.trans eb.symm) (ha'.trans hb'.symm) hk.2.1 hk.2.2

/-- **The derived log is the largest one `Recorded` allows.** Every honest entry of a
domain-`d` log that satisfies `Recorded` is an entry of `voteLog` (with its own signature). -/
theorem voteLog_largest {d : Domain} {sigs : Nat → Nat → Nat} {L : Log} (rcd : Recorded H d L)
    {key t : Nat} {f : VotePreimage.Fields} {sig : Nat} (honest : C.Honest key)
    (logged : L key t = some (f, sig)) (dm : d.matches (project f)) :
    voteLog C H d sigs key t = some (f, sigs key t) := by
  have ev := rcd key t f sig logged dm
  have hc : C.Honest key ∧ ∃ g, d.matches (project g) ∧ event (project g) = H.events key t :=
    ⟨honest, f, dm, ev.symm⟩
  unfold voteLog
  rw [@dif_pos _ (Classical.propDecidable _) hc]
  have spec := Classical.choose_spec hc.2
  rw [fields_unique spec.1 dm (spec.2.trans ev)]

/-- The aggregate origin premise against any recorded log implies it against `voteLog`. -/
theorem routeOrigin_of {d : Domain} {agg : RouteCertificate.Aggregate} {reached : RouteOrigin.Reached}
    {L : Log} (sigs : Nat → Nat → Nat) (rcd : Recorded H d L)
    (origin : RouteOrigin.HonestOrigin C d agg L reached) :
    RouteOrigin.HonestOrigin C d agg (voteLog C H d sigs) reached := by
  intro ks f sig dm seen ok key mem member honest
  obtain ⟨t, _, logged⟩ := origin ks f sig dm seen ok key mem member honest
  exact ⟨t, sigs key t, voteLog_largest rcd honest logged dm⟩

/-- The single-signature origin premise against any recorded log implies it against
`voteLog`. -/
theorem voteOrigin_of {d : Domain} {backend : VoteAuthentication.Backend} {reached : VoteOrigin.Reached}
    {L : Log} (sigs : Nat → Nat → Nat) (rcd : Recorded H d L)
    (origin : VoteOrigin.HonestOrigin C d backend L reached) :
    VoteOrigin.HonestOrigin C d backend (voteLog C H d sigs) reached := by
  intro key f sig member honest dm seen ok
  obtain ⟨t, _, logged⟩ := origin key f sig member honest dm seen ok
  exact ⟨t, sigs key t, voteLog_largest rcd honest logged dm⟩

/-- **The timeout signing log of the runs**: an honest key's entry at `s` is its timeout
event at `s`. -/
def timeoutLog (C : Committee) (H : History C) (p s : Nat) : Option (Nat × Option Nat) :=
  if C.faulty p then none else
    match H.events p s with
    | .timeout w r => some (w, r)
    | _ => none

theorem timeoutLog_some {p s w : Nat} {r : Option Nat} (logged : timeoutLog C H p s = some (w, r)) :
    C.Honest p ∧ H.events p s = .timeout w r := by
  unfold timeoutLog at logged
  cases hf : C.faulty p
  · rw [hf] at logged
    refine ⟨hf, ?_⟩
    simp only [Bool.false_eq_true, if_false] at logged
    split at logged
    · rename_i w' r' he
      simp only [Option.some.injEq, Prod.mk.injEq] at logged
      obtain ⟨rfl, rfl⟩ := logged
      exact he
    · cases logged
  · rw [hf] at logged
    simp at logged

/-- **`TcSetting.timeoutRecorded`, derived.** -/
theorem timeoutLog_recorded :
    ∀ p s w r, timeoutLog C H p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r :=
  fun _ s _ _ logged _ => ⟨s, (timeoutLog_some logged).2⟩

/-- Every honest entry of a timeout log that satisfies `timeoutRecorded` is (at some index)
an entry of `timeoutLog`. -/
theorem timeoutLog_largest {L : Nat → Nat → Option (Nat × Option Nat)}
    (rcd : ∀ p s w r, L p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r)
    {p s w : Nat} {r : Option Nat} (honest : C.Honest p) (logged : L p s = some (w, r)) :
    ∃ s', timeoutLog C H p s' = some (w, r) := by
  obtain ⟨s', ev⟩ := rcd p s w r logged honest
  refine ⟨s', ?_⟩
  have hf : C.faulty p = false := honest
  unfold timeoutLog
  rw [hf, ev]
  rfl

theorem timeoutOrigin_of {v : CompiledVerifierProgram.Verifier} {h₀ : UInt64}
    {tmo : CompiledTcVerifierProgram.TmoArgs → List UInt8} {multi : CompiledTcVerifierProgram.MultiAggregate}
    {treached : List (List Nat × List UInt8) → Nat → Prop} {L : Nat → Nat → Option (Nat × Option Nat)}
    (rcd : ∀ p s w r, L p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r)
    (origin : TimeoutOrigin C v h₀ tmo multi treached L) :
    TimeoutOrigin C v h₀ tmo multi treached (timeoutLog C H) := by
  intro groups sig seen ok ks a mem inst ep ctx height key inKs member honest
  obtain ⟨s, logged⟩ := origin groups sig seen ok ks a mem inst ep ctx height key inKs member honest
  exact timeoutLog_largest rcd honest logged

theorem signatureOrigin_of {v : CompiledVerifierProgram.Verifier} {h₀ : UInt64}
    {tmo : CompiledTcVerifierProgram.TmoArgs → List UInt8} {verify : CompiledFormTcProgram.Verify}
    {vreached : Nat → List UInt8 → Nat → Prop} {L : Nat → Nat → Option (Nat × Option Nat)}
    (rcd : ∀ p s w r, L p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r)
    (origin : CompiledFormTc.SignatureOrigin C v h₀ tmo verify vreached L) :
    CompiledFormTc.SignatureOrigin C v h₀ tmo verify vreached (timeoutLog C H) := by
  intro pk a sig seen ok inst ep ctx height member honest
  obtain ⟨s, logged⟩ := origin pk a sig seen ok inst ep ctx height member honest
  exact timeoutLog_largest rcd honest logged

/-! ## 2. The settings without the two derived fields -/

/-- What the verifier settings keep once `recorded` and `timeoutRecorded` are derived. -/
structure Base (C : Committee) (H : History C) where
  /-- **[obs]** The height of the runs (`Core.height`; `verify_tc_cached` checks `tc.height`). -/
  height : UInt64
  /-- **[obs]** The verifier `config(h)` at each height. -/
  ctx : UInt64 → CompiledVerifierProgram.Verifier
  /-- **[obs]** Its committee keys are `C`'s. -/
  members : ∀ h, (ctx h).members = C.members
  /-- **[obs]** At most 1024 validators. -/
  bound : C.members.length ≤ 1024
  /-- **[obs]** The verdicts of `Crypto::verify_aggregate`. -/
  agg : CompiledVerifierProgram.Aggregate
  /-- **[obs]** The aggregate verifications the receiver ran. -/
  reached : RouteOrigin.Reached
  /-- **[obs]** The signature each honest signing returned (read only by own pool shares). -/
  sigs : Nat → Nat → Nat
  /-- **[crypto]** `RouteOrigin.HonestOrigin` against the derived log, at this height. -/
  origin : RouteOrigin.HonestOrigin C (CompiledVerifier.domain (ctx height) height) agg
    (voteLog C H (CompiledVerifier.domain (ctx height) height) sigs) reached
  /-- **[obs]** The verdicts of `Crypto::verify_aggregate_multi`. -/
  multi : CompiledTcVerifierProgram.MultiAggregate
  /-- **[obs]** The multi-aggregate verifications the receiver ran. -/
  treached : List (List Nat × List UInt8) → Nat → Prop
  /-- **[crypto]** `TimeoutOrigin` against the derived timeout log, over the compiled
  `tmo_preimage` (`TmoEncoderProgram.tmoBytes`). -/
  timeoutOrigin : TimeoutOrigin C (ctx height) height TmoEncoderProgram.tmoBytes multi treached (timeoutLog C H)
  /-- **[obs]** The verdicts of the single-signature `Crypto::verify`. -/
  verify : CompiledFormTcProgram.Verify
  /-- **[obs]** The single-signature verifications the receiver ran. -/
  vreached : Nat → List UInt8 → Nat → Prop
  /-- **[crypto]** `CompiledFormTc.SignatureOrigin` against the derived timeout log, over the
  compiled `tmo_preimage`. -/
  signatureOrigin : CompiledFormTc.SignatureOrigin C (ctx height) height TmoEncoderProgram.tmoBytes verify vreached
    (timeoutLog C H)

/-- The bytes of `tmo_preimage`: the compiled encoder `TmoEncoderProgram.tmoBytes` (read from
the reducer MIR by `scripts/formal/sumeragi_tmo_encoder_mir.py`). Not a field: every `Base`
uses the compiled encoder. -/
abbrev Base.tmo (_B : Base C H) : CompiledTcVerifierProgram.TmoArgs → List UInt8 := TmoEncoderProgram.tmoBytes

/-- The vote domain of the runs. -/
def Base.dom (B : Base C H) : Domain := CompiledVerifier.domain (B.ctx B.height) B.height

/-- Reached aggregate verifications over vote preimages of height `h₀`. -/
def reachedAt (h₀ : UInt64) (reached : RouteOrigin.Reached) : RouteOrigin.Reached :=
  fun ks bytes sig => reached ks bytes sig ∧ ∀ f : VotePreimage.Fields, VotePreimage.encode f = bytes → f.height = h₀

/-! ## 3. The derived settings -/

/-- **The QC setting**, with `recorded` derived (`voteLog_recorded`). -/
noncomputable def qcSetting (B : Base C H) : QcSetting C H where
  ctx := B.ctx
  members := B.members
  bound := B.bound
  agg := B.agg
  log := voteLog C H B.dom B.sigs
  reached := reachedAt B.height B.reached
  origin h := by
    intro ks f sig dm seen ok key mem member honest
    have hh : h = B.height := by
      have hp := dm.2.2
      simp only [VoteAuthentication.project, CompiledVerifier.domain] at hp
      exact hp.symm.trans (seen.2 f rfl)
    subst hh
    exact B.origin ks f sig dm seen.1 ok key mem member honest
  recorded _ := voteLog_recorded _ _ _

/-- **The TC setting**, with `timeoutRecorded` derived (`timeoutLog_recorded`). -/
noncomputable def tcSetting (B : Base C H) : TcSetting C H (qcSetting B) where
  height := B.height
  multi := B.multi
  tmo := B.tmo
  treached := B.treached
  tlog := timeoutLog C H
  timeoutOrigin := B.timeoutOrigin
  timeoutRecorded := timeoutLog_recorded

/-- The QC contract of the runs. -/
noncomputable abbrev qcOf (B : Base C H) : CompiledJustify.QcContract C H := qcContract (qcSetting B)

/-- The TC contract of the runs. -/
noncomputable abbrev tcOf (B : Base C H) : CompiledJustify.TcContract C H (qcOf B) :=
  tcContract (qcSetting B) (tcSetting B)

theorem okOf {B : Base C H} {t : Tc} (h : TcAccepts (qcSetting B) (tcSetting B) true t) :
    (tcOf B).ok t = true :=
  @decide_eq_true _ (Classical.propDecidable _) h

theorem okHighOf {B : Base C H} {t : Tc} (h : TcAccepts (qcSetting B) (tcSetting B) false t) :
    (tcOf B).okHigh t = true :=
  @decide_eq_true _ (Classical.propDecidable _) h

/-! ## 4. Compiled evidence -/

/-- **[obs] A record that `restore_round` received** on the `Core` view `core` (package
`record`): `x` is the `Ok` value of the compiled `SafetyRecord::decode` (`decoded`; the record
`restore_round` receives is the `Some` that `take_restore` took from a slot `Core::restore`
filled from `read_record`'s decode: `CompiledRecordCheck.takeRestore_slots`,
`restore_setRestore`, `readRecord_consistent`), the compiled `record_matches_tip` returned
`true` on it (`tip`), and `Core.height` is the height of the runs (`setting`, as
`PoolStep.received.core`). -/
structure RecordIn (B : Base C H) (core : CompiledRestore.CoreView SafetyRecord) (x : SafetyRecord) : Prop where
  decoded : ∃ (chk : CompiledRecordCheck.Checks)
      (frame : Nat → Except CompiledRecordCheck.RecordError SafetyRecord)
      (prepareSigOk proposalSigOk : SafetyRecord → Bool) (bytes : Nat),
    CompiledRecordCheck.decode chk frame prepareSigOk proposalSigOk bytes = .ok x
  tip : CompiledRestore.matchesTip core (toRestore x) = true
  setting : core.height = B.height

/-- The vote the compiled `build_timeout` returns carries the context height read after signing,
the requested view and certificate, and the member index. -/
theorem built_fields {before after : TimeoutBuildContext} {slot : Nat} {member : UInt32} {w : View}
    {carried : Option CompiledVerifierProgram.Qc} {sign : TimeoutSignerArgs → Option Nat}
    {vote : BuiltTimeoutVote CompiledVerifierProgram.Qc}
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView before after slot member w carried sign = some vote) :
    vote.height = after.height ∧ vote.view = w ∧ vote.highPqc = carried ∧ vote.memberIndex = member := by
  unfold buildTimeoutNormal at emitted
  split at emitted
  · cases emitted
  · cases emitted
    exact ⟨rfl, rfl, rfl, rfl⟩

end Sumeragi.CompiledRules

/-! ## 4a. The derived vote-pool steps

`FormedQc` takes its chain from the fresh pool as `VotePoolShares.CReentry`: a chain of derived
steps whose premises are compiled-call results, observations, the fault model and, for an own
share, the issued vote's event in the key's history (`ev`). A `Compiled` value therefore cannot
carry an own share without its event. The steps are stated here, below `Base` and `voteLog`,
so that `FormedQc` can name them; `VotePoolShares` derives `ev` from the run (`written_event`,
`prepare_written`, `commit_written`, `released_event`). The one remaining statement about the
Rust is `RetainedSignature`, stated once, at a Prepare cache hit (`CStep.ownPrepareHit`). -/
namespace Sumeragi.VotePoolShares

open CompiledSigningProgram (RecordInput OwnVote recordVote retained)
open CompiledSigningTrace (voteEvent)
open CompiledRules (Base voteLog fields_unique)
open FormationReentry (Context Logged Step Reentry State dataFields ownShare)
open VoteAuthentication (project)
open VotePoolAgreement (Domain event)
open VotePool (Vote put)

variable {C : Committee} {H : History C}

theorem voteEvent_eq (v : OwnVote) : voteEvent v = event (dataFields v.data) := by
  obtain ⟨⟨phase, _, _, _, _⟩, _, _⟩ := v
  cases phase <;> rfl

/-- **Logged from the history.** Under the derived log, the committee key at index `m` signed
`g` with signature `sig` if that key is honest, `g` is in the domain and has a byte preimage,
the key's history has `g`'s event at index `u`, and `B.sigs key u = sig`. -/
theorem logged_of_event {B : Base C H} (x : Context C B.dom) (log : x.log = voteLog C H B.dom B.sigs)
    {m key u sig : Nat} {g : VotePool.Fields} (slot : C.members[m]? = some key) (honest : C.Honest key)
    (dm : B.dom.matches g) (bytes : ∃ f, project f = g) (ev : H.events key u = event g)
    (signed : B.sigs key u = sig) : Logged x m g sig := by
  obtain ⟨f, rfl⟩ := bytes
  have hc : C.Honest key ∧ ∃ f', B.dom.matches (project f') ∧ event (project f') = H.events key u :=
    ⟨honest, f, dm, ev.symm⟩
  have spec := Classical.choose_spec hc.2
  refine ⟨key, slot, u, Classical.choose hc.2, ?_, ?_⟩
  · rw [log]
    unfold voteLog
    rw [@dif_pos _ (Classical.propDecidable _) hc, signed]
  · rw [fields_unique spec.1 dm (spec.2.trans ev)]

/-- The receiver's own key at one `record_vote` call. -/
structure OwnKey (B : Base C H) (i : RecordInput) (key : Nat) : Prop where
  /-- [obs] The selected signing key is the committee key at the call's member index
  (`select_keys`; the signer slot and the member index agree). -/
  slot : C.members[i.memberIndex.toNat]? = some key
  /-- [fault] The receiver is honest. -/
  honest : C.Honest key
  /-- [obs] The call's vote fields are the projection of the bytes it signs (`vote_preimage`). -/
  bytes : ∃ f, project f = dataFields i.data

/-- **The issued signature is logged** once the key's history has the issued vote's event at
an index `u` whose signature (`B.sigs key u`) is the issued one. -/
theorem issued_logged {B : Base C H} {x : Context C B.dom} (log : x.log = voteLog C H B.dom B.sigs)
    (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v)
    (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
    {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v) (signed : B.sigs key u = v.signature) :
    Logged x i.memberIndex.toNat (dataFields i.data) v.signature := by
  obtain ⟨data, _, _⟩ := CompiledSigning.recordStep i issued
  refine logged_of_event x log own.slot own.honest domain own.bytes ?_ signed
  rw [ev, voteEvent_eq, data]

/-- **[rust] The retained signature of a Prepare cache hit** is the signature returned at its
reservation's event: on a cache hit `record_vote` returns the signature the record retains, and
this premise says that it is `B.sigs key u`, the signature the key's signing returned at the
index `u` of the reservation's event. Stated once, at `CStep.ownPrepareHit`. -/
def RetainedSignature (B : Base C H) (key u sig : Nat) : Prop := B.sigs key u = sig

/-- **`Step.own` from the issued vote's event** in the key's history and its signature
(`issued_logged`). Only the issued signature is constrained (`Step.own`'s `logged`). -/
theorem _root_.Sumeragi.FormationReentry.Step.own' {n : Nat} {B : Base C H} {x : Context C B.dom}
    (log : x.log = voteLog C H B.dom B.sigs) {s t : State} (i : RecordInput) (v : OwnVote)
    (issued : (recordVote i).vote = some v)
    (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
    (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
    (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
    (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
    {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v) (signed : B.sigs key u = v.signature) :
    Step n x s t :=
  .own i v issued record recorded signer keepsSigner domain (issued_logged log i issued domain own ev signed) height
    pool

/-- **An own Commit cast** is a single plain `Step.own` (`Step.own'`): the step's premise is the
issued signature being logged, so the Commit cast no longer owes the retained Prepare signature
(`retained_commit_refuted`) and needs no detour through a cleared record. -/
theorem _root_.Sumeragi.FormationReentry.Reentry.ownCommit' {n : Nat} {B : Base C H} {x : Context C B.dom}
    (log : x.log = voteLog C H B.dom B.sigs) {s t : State} (i : RecordInput) (v : OwnVote)
    (issued : (recordVote i).vote = some v)
    (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
    (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
    (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
    (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
    {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v) (signed : B.sigs key u = v.signature) :
    Reentry n x s t :=
  .single (FormationReentry.Step.own' log i v issued record recorded signer keepsSigner domain height pool own ev
    signed)

/-- **`Step.remote` from the compiled `on_vote`** (`CompiledOnVote.remote`). -/
theorem _root_.Sumeragi.FormationReentry.Step.remote' {n : Nat} {c : Committee} {d : Domain}
    {x : Context c d} {s t : State} (core : ReceiveVote.Core) (v : Vote)
    (inserted : CompiledOnVoteProgram.reachesInsert (CompiledPoolProgram.verifyVote x.config) core
      x.config.committee.length v = true)
    (atHeight : core.height = d.height) (observed : CompiledOnVote.Observed x core v)
    (height : t.site.height = s.site.height) (signer : t.signer = s.signer) (pool : t.pool = put n s.pool v) :
    Step n x s t :=
  .remote v (CompiledOnVote.remote x core v inserted atHeight observed) height signer pool

/-- One derived step. Its premises are compiled-call results, observations, the fault model,
and the issued vote's event in the history (`ev`, derived by `written_event`,
`prepare_written`, `commit_written` or `released_event` from the run). -/
inductive CStep (n : Nat) (B : Base C H) (x : Context C B.dom) : State → State → Prop where
  | keep {s t : State} (sub : ∀ k w i v, t.pool k w i = some v → s.pool k w i = some v)
      (height : t.site.height = s.site.height) (signer : t.signer = s.signer) : CStep n B x s t
  /-- A Prepare signed at this call (the record retains no signature, `fresh`): its event is the
  stretch's own (`prepare_written`) and `signed` [obs] is the signature returned there. -/
  | ownPrepare {s t : State} (i : RecordInput) (v : OwnVote) (issued : (recordVote i).vote = some v)
      (phase : i.data.phase = .prepare) (fresh : retained i = none)
      (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
      (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
      (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
      (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
      {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v)
      (signed : B.sigs key u = v.signature) : CStep n B x s t
  /-- A Prepare cache hit: `record_vote` returns the signature the record retains (`hit`); its
  event is the reservation's, earlier in the run (`released_event`), and the retained signature
  is the one returned there (`retainedSig`, **[rust]** `RetainedSignature`). -/
  | ownPrepareHit {s t : State} (i : RecordInput) (v : OwnVote) (issued : (recordVote i).vote = some v)
      (phase : i.data.phase = .prepare) (hit : retained i = some v.signature)
      (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
      (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
      (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
      (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
      {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v)
      (retainedSig : RetainedSignature B key u v.signature) : CStep n B x s t
  /-- A Commit, signed at this call: its event is the stretch's own (`commit_written`) and
  `signed` [obs] is the signature returned there. -/
  | ownCommit {s t : State} (i : RecordInput) (v : OwnVote) (issued : (recordVote i).vote = some v)
      (phase : i.data.phase = .commit)
      (record : s.record = i.safety) (recorded : t.record = (recordVote i).safety)
      (signer : s.signer = some i.memberIndex.toNat) (keepsSigner : t.signer = s.signer)
      (domain : i.data.instanceId = B.dom.instanceId ∧ i.data.epoch = B.dom.epoch ∧ i.data.height = B.dom.height)
      (height : t.site.height = s.site.height) (pool : t.pool = put n s.pool (ownShare v))
      {key u : Nat} (own : OwnKey B i key) (ev : H.events key u = voteEvent v)
      (signed : B.sigs key u = v.signature) : CStep n B x s t
  | remote {s t : State} (core : ReceiveVote.Core) (v : Vote)
      (inserted : CompiledOnVoteProgram.reachesInsert (CompiledPoolProgram.verifyVote x.config) core
        x.config.committee.length v = true)
      (atHeight : core.height = B.dom.height) (observed : CompiledOnVote.Observed x core v)
      (height : t.site.height = s.site.height) (signer : t.signer = s.signer) (pool : t.pool = put n s.pool v) :
      CStep n B x s t
  | later {s t : State} (beyond : B.dom.height.toNat < t.site.height.toNat) : CStep n B x s t

/-- A finite chain of derived steps. -/
inductive CReentry (n : Nat) (B : Base C H) (x : Context C B.dom) : State → State → Prop where
  | refl (s : State) : CReentry n B x s s
  | step {s t u : State} (first : CStep n B x s t) (rest : CReentry n B x t u) : CReentry n B x s u

theorem CStep.reentry {n : Nat} {B : Base C H} {x : Context C B.dom} (log : x.log = voteLog C H B.dom B.sigs)
    {s t : State} (st : CStep n B x s t) : Reentry n x s t := by
  cases st with
  | keep sub height signer => exact .single (.keep sub height signer)
  | ownPrepare i v issued _ _ record recorded signer keepsSigner domain height pool own ev signed =>
    exact .single (FormationReentry.Step.own' log i v issued record recorded signer keepsSigner domain height
      pool own ev signed)
  | ownPrepareHit i v issued _ _ record recorded signer keepsSigner domain height pool own ev retainedSig =>
    exact .single (FormationReentry.Step.own' log i v issued record recorded signer keepsSigner domain height
      pool own ev retainedSig)
  | ownCommit i v issued _ record recorded signer keepsSigner domain height pool own ev signed =>
    exact FormationReentry.Reentry.ownCommit' log i v issued record recorded signer keepsSigner domain height pool
      own ev signed
  | remote core v inserted atHeight observed height signer pool =>
    exact .single (FormationReentry.Step.remote' core v inserted atHeight observed height signer pool)
  | later beyond => exact .single (.later beyond)

theorem CReentry.reentry {n : Nat} {B : Base C H} {x : Context C B.dom} (log : x.log = voteLog C H B.dom B.sigs)
    {s t : State} (run : CReentry n B x s t) : Reentry n x s t := by
  induction run with
  | refl s => exact .refl s
  | step first _ ih => exact (first.reentry log).trans ih

end Sumeragi.VotePoolShares

namespace Sumeragi.CompiledRules

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant
open CompiledJustify (Tc TcSound QcSound Digests Good Route)
open CompiledJustifyProgram (ProposalIn Held TcHead onProposalAccepts justifyEnters certifiedResults accept)
open CompiledLearnProgram (QcIn Via TcIn TimeoutIn onQc onTcEnters timeoutQc newerTc onQcGuard raises)
open CompiledCertCacheProgram (Cache QcCall TcCall FormTcCall Op run reset verifyQcCached verifyTcCached)
open CompiledCertCache (Covered)
open OwnProposalJustified (Stored Write Writes SoundHead Accepted)
open CompiledOwnProposalProgram (SendIn sendProposal)
open CompiledOwnProposal (Sent Rule)
open OwnProposalGate (SentDerived AcceptedDerived)
open VerifierContracts (QcSetting TcSetting qcContract tcContract Accepts TcAccepts TimeoutOrigin)
open VoteAuthentication (project Log Recorded)
open VotePoolAgreement (Domain event)
open VotePool (QC)
open SigningRefinement (View)
open CompiledVerifier (toQC)
open CompiledRecordCheck (SafetyRecord RecordedTimeout toRestore)
open RestoredRecordRules (QcBridge TcBridge)

variable {C : Committee} {H : History C}

/-- **A locally formed QC**: one `FormationReentry` formation call at this receiver, whose
context log is the derived `voteLog`. `origin` [crypto]. Pool custody at the call is derived:
the pool is reached from the fresh pool `VotePool.empty` that `enter_height` installs
(`fresh` [obs], at this height: `entered` [obs]) by a chain of derived steps
(`steps : VotePoolShares.CReentry`: each own share with its event in the key's history, each
remote share through the compiled `on_vote`; a Prepare cache hit's retained signature is the
[rust] `VotePoolShares.RetainedSignature`), and the call is at this height (`current` [obs]). -/
inductive FormedQc (B : Base C H) (q : QC) : Prop where
  | mk (x : FormationReentry.Context C B.dom) (log : x.log = voteLog C H B.dom B.sigs)
      (origin : VoteOrigin.HonestOrigin C B.dom x.backend x.log x.reached)
      (start : FormationReentry.State) (fresh : start.pool = VotePool.empty)
      (entered : start.site.height = B.dom.height)
      (s : FormationReentry.State) (steps : VotePoolShares.CReentry C.members.length B x start s)
      (current : s.site.height = B.dom.height)
      (agg : VotePool.Aggregate) (vote : VotePool.Vote)
      (call : FormationReentry.Call C.members.length x s.pool agg vote q)

/-- **Pool custody, derived** (`FormedQc`'s former `held`): `FormationReentry.Reentry.inv` from
the fresh pool, which is in custody (`VotePool.emptyCustody`). -/
theorem FormedQc.held {B : Base C H} {x : FormationReentry.Context C B.dom} {start s : FormationReentry.State}
    (fresh : start.pool = VotePool.empty) (entered : start.site.height = B.dom.height)
    (steps : FormationReentry.Reentry C.members.length x start s) (current : s.site.height = B.dom.height) :
    VotePool.Custody C.members.length s.pool (FormationReentry.Counted x) := by
  have start_inv : FormationReentry.Inv C.members.length x start :=
    ⟨by rw [entered]; exact Nat.le_refl _, fun _ => by rw [fresh]; exact VotePool.emptyCustody _ _⟩
  exact (steps.inv start_inv).2 current

theorem FormedQc.sound {B : Base C H} {q : QC} (f : FormedQc B q) : QcSound H q := by
  obtain ⟨x, log, origin, start, fresh, entered, s, steps, current, agg, vote, call⟩ := f
  have rcd : Recorded H B.dom x.log := by rw [log]; exact voteLog_recorded _ _ _
  obtain ⟨same, _, cert⟩ := FormationReentry.Formation.certified
    (⟨x, origin, rcd, s.pool, FormedQc.held fresh entered (steps.reentry log) current, agg, vote, q, call⟩ :
      FormationReentry.Formation H B.dom)
  dsimp only at same cert
  show HonestCertified H (event q.fields)
  rw [same]
  exact cert

/-! ### The evidence cluster

The cache, the `on_verified_tc` entries, the `on_qc` routes, a locally formed TC, the timeout
pool and the lock refer to one another (a cache holds formed TCs; a formed TC's pool holds
timeouts checked against the lock; the lock was stored by a routed `on_qc` call, whose route
may be a TC). They are one inductive `Ev`, indexed by what the evidence is for (`Goal`), so
that every derivation is a finite tree and `Ev.sound` is one induction. -/

/-- What a piece of compiled evidence is for. -/
inductive Goal where
  /-- One cache operation. -/
  | step (o : Op)
  /-- The cache of the height. -/
  | cache (c : Cache)
  /-- `on_verified_tc(t, _)` was entered. -/
  | entered (t : Tc)
  /-- What was checked before `on_qc(j.qc, j.via)`. -/
  | route (j : QcIn)
  /-- `try_form_tc` formed `t`. -/
  | formedTc (t : Tc)
  /-- `Core.timeouts` of key slot `me` is `pool`. -/
  | reach (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
  /-- One write of `Core.timeouts`. -/
  | poolStep (me : Nat) (pool pool' : CompiledTimeoutPoolProgram.Pool)
  /-- `Core.high_pqc` holds `qc`. -/
  | lock (qc : CompiledVerifierProgram.Qc)
  /-- The safety record's `RecordedTimeout` is `r` (a `sign_timeout` reservation). -/
  | recorded (r : UInt64 × Option CompiledVerifierProgram.Qc)

/-- What each kind of evidence establishes: the statement the existing theorems take. -/
def Goal.Sound (B : Base C H) (D : Digests H) : Goal → Prop
  | .step o => CompiledJustify.Step D (qcOf B) (tcOf B) o
  | .cache c => Covered (Good D) c
  | .entered t => Stored D (qcOf B) (tcOf B) t
  | .route j => Route D (qcOf B) (tcOf B) j
  | .formedTc t => TcSound H t
  | .reach me pool => CompiledTimeoutPool.Reach (qcSetting B) (tcSetting B) D B.verify B.vreached me pool
  | .poolStep me pool pool' =>
    CompiledTimeoutPool.PoolStep (qcSetting B) (tcSetting B) D B.verify B.vreached me pool pool'
  | .lock qc => QcSound H (toQC qc) ∧ qc.fields.kind = .prepare
  | .recorded r => CompiledTimeoutPool.RecordCarried H r

/-- **Compiled evidence.** Every soundness field of the existing statements is replaced by an
observation of a compiled call or by nested evidence. Constructor groups:

* `step*` (`CompiledJustify.Step`): `verify_qc`/`verify_tc` returned `Ok` on the certificate
  (`Accepts`/`TcAccepts`, [obs]; asked only for a certificate of the runs' height, and for a TC
  only when `verify_tc_cached`'s height check passed), a `FormedQc`, a formed TC,
  `restore_round`'s insertions after `record_matches_tip` (`stepRestore`; the parent CommitQC
  is of the height below by `CompiledRecordCheck.Spec.parent`), or a lookup;
* `cache`: `reset` by `enter_height`, then compiled operations (`CompiledJustify.covered_height`);
* `entered*` (`OwnProposalJustified.Stored`): `on_tc` or `check_justify` after
  `verify_tc_cached` on a compiled cache, or `try_form_tc`;
* `route*` (`CompiledJustify.Route`);
* `formedTc`: the premises of `CompiledTimeoutPool.formedReach` (package `pooled`), the pool
  given by `reach*`;
* `pool*` (`CompiledTimeoutPool.PoolStep`, one per caller of `timeout_insert`) with pooled's
  premises, except that `received.lockSound` and the kind and soundness parts of
  `own.lockOk` are `lock` evidence, `own.reservedOk`'s `RecordCarried` is `recorded`
  evidence, `received.covered`/`ok` are a compiled cache and `Accepts`, and the restored step
  is built from a `RecordIn` record (`RestoredRecordRules.restoredStep`);
* `recorded*`: the reservation was restored from a `RecordIn` record or stored by an earlier
  `sign_timeout` of the same view;
* `lock*`: the lock was stored by an `on_qc(j.qc, _)` call that changed it, with its route
  (`same : j.qc = toQC qc` [obs]: the stored `Core.high_pqc` is the QC passed), or restored
  by `restore_round` from a `RecordIn` record. -/
inductive Ev (B : Base C H) (D : Digests H) : Goal → Prop where
  | stepQc (q : QC) (i : QcCall) (digest : i.digest = D.digest (.qc q))
      (ok : i.verified = true → q.fields.height = D.height → Accepts B.ctx B.agg (reachedAt B.height B.reached) q) :
      Ev B D (.step (.qc i))
  | stepTc (t : Tc) (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → i.tcHeight = i.height → TcAccepts (qcSetting B) (tcSetting B) true t)
      (withHigh : i.withHigh = true → i.tcHeight = i.height → TcAccepts (qcSetting B) (tcSetting B) false t) :
      Ev B D (.step (.tc i))
  | stepFormedQc (q : QC) (d : Nat) (digest : d = D.digest (.qc q)) (formed : FormedQc B q) :
      Ev B D (.step (.formedQc d))
  | stepFormedTc (t : Tc) (i : FormTcCall) (digest : i.formed = some (D.digest (.tc t)))
      (formed : Ev B D (.formedTc t)) : Ev B D (.step (.formedTc i))
  | stepLookup (d : Nat) : Ev B D (.step (.lookup d))
  | stepRestore (r : CompiledCertCacheProgram.RestoreCall) {core : CompiledRestore.CoreView SafetyRecord}
      {x : SafetyRecord} (rin : RecordIn B core x)
      (lockDigest : ∀ d, r.lock = some d → ∃ qc, x.lock = some qc ∧ d = D.digest (.qc (toQC qc)))
      (lockBridge : ∀ qc, x.lock = some qc → QcBridge (qcSetting B) core qc)
      (parentDigest : ∀ d, r.parent = some d → ∃ qc, x.parentCommitQc = some qc ∧ d = D.digest (.qc (toQC qc)))
      (highDigest : ∀ d, r.highTc = some d →
        ∃ tc, x.highTc = some tc ∧ d = D.digest (.tc (CompiledTcVerifier.denote C.members tc true)))
      (highBridge : ∀ tc, x.highTc = some tc → TcBridge (qcSetting B) (tcSetting B) core tc)
      (same : D.height = B.height) :
      Ev B D (.step (.restore r))
  | cache (c₀ : Cache) (cap : Nat) (ops : List Op) (steps : ∀ o ∈ ops, Ev B D (.step o)) :
      Ev B D (.cache (run (reset c₀ cap) ops))
  | enteredOnTc (t : Tc) (o : TcIn) (enters : onTcEnters o = true) (c : Cache) (cache : Ev B D (.cache c))
      (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → TcAccepts (qcSetting B) (tcSetting B) true t)
      (withHigh : i.withHigh = true → TcAccepts (qcSetting B) (tcSetting B) false t)
      (observed : (verifyTcCached i c).1 = o.verified) (tcHeight : i.tcHeight = t.head.height)
      (core : i.height = D.height) : Ev B D (.entered t)
  | enteredCheckJustify (t : Tc) (p : ProposalIn) (enters : justifyEnters p = some t.head) (pos : p.view ≠ 0)
      (c : Cache) (cache : Ev B D (.cache c)) (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → TcAccepts (qcSetting B) (tcSetting B) true t)
      (withHigh : i.withHigh = true → TcAccepts (qcSetting B) (tcSetting B) false t)
      (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height) : Ev B D (.entered t)
  | enteredFormTc (t : Tc) (formed : Ev B D (.formedTc t)) : Ev B D (.entered t)
  | routeWire (j : QcIn) (via : j.via = .wire) (c : Cache) (cache : Ev B D (.cache c)) (i : QcCall)
      (digest : i.digest = D.digest (.qc j.qc))
      (ok : i.verified = true → Accepts B.ctx B.agg (reachedAt B.height B.reached) j.qc)
      (observed : (verifyQcCached i c).1 = j.verified) (core : j.height = D.height) : Ev B D (.route j)
  | routeTimeout (j : QcIn) (via : j.via = .timeout) (o : TimeoutIn) (passed : timeoutQc o = some j.qc)
      (same : j.lock = o.lock) (c : Cache) (cache : Ev B D (.cache c)) (i : QcCall)
      (digest : i.digest = D.digest (.qc j.qc))
      (ok : i.verified = true → Accepts B.ctx B.agg (reachedAt B.height B.reached) j.qc)
      (observed : (verifyQcCached i c).1 = o.verified) (core : j.height = D.height) : Ev B D (.route j)
  | routeTc (j : QcIn) (via : j.via = .tc) (t : Tc) (high : t.head.high = some j.qc)
      (entered : Ev B D (.entered t)) : Ev B D (.route j)
  | routeFormed (j : QcIn) (via : j.via = .formed) (formed : FormedQc B j.qc) : Ev B D (.route j)
  | formedTc (t : Tc) (me : Nat) (timeouts : CompiledTimeoutPoolProgram.Pool)
      (reach : Ev B D (.reach me timeouts)) (aggregate : List Nat → Option Nat) (highTc : Option UInt64)
      (view : UInt64) (raw : CompiledTcVerifierProgram.TimeoutCert)
      (formedTc : CompiledFormTcProgram.tryFormTc C.members aggregate highTc timeouts view = some raw)
      (den : CompiledTcVerifier.Denotes C.members raw t) : Ev B D (.formedTc t)
  | reachFresh (me n : Nat) : Ev B D (.reach me (CompiledTimeoutPoolProgram.freshPool n))
  | reachStep (me : Nat) {pool pool' : CompiledTimeoutPoolProgram.Pool} (prior : Ev B D (.reach me pool))
      (st : Ev B D (.poolStep me pool pool')) : Ev B D (.reach me pool')
  | poolReceived (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool) (t : CompiledFormTcProgram.TimeoutVote)
      (i : CompiledTimeoutPoolProgram.TimeoutCall) (core : i.coreHeight = B.height)
      (inserts : CompiledTimeoutPoolProgram.onTimeoutInserts (B.ctx B.height) B.verify B.tmo i t = true)
      (seen : CompiledTimeoutPool.SigSeen B.vreached B.tmo (B.ctx B.height) t)
      (lockEv : ∀ qc, t.highPqc = some qc → i.lock = some qc → Ev B D (.lock qc))
      (c : Cache) (cache : Ev B D (.cache c)) (call : QcCall)
      (digest : ∀ qc, t.highPqc = some qc → call.digest = D.digest (.qc (toQC qc)))
      (ok : ∀ qc, t.highPqc = some qc → call.verified = true →
        Accepts B.ctx B.agg (reachedAt B.height B.reached) (toQC qc))
      (observed : (verifyQcCached call c).1 = i.verified) (same : D.height = B.height) :
      Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t))
  | poolOwn (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool) (t : CompiledFormTcProgram.TimeoutVote)
      (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32) (w : View) (lock : Option CompiledVerifierProgram.Qc)
      (reserved : Option (UInt64 × Option CompiledVerifierProgram.Qc)) (carried : Option CompiledVerifierProgram.Qc)
      (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote CompiledVerifierProgram.Qc)
      (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView ctx ctx slot member w carried sign = some vote)
      (selected : carried = (reserved.map Prod.snd).getD lock)
      (asPooled : t.height = vote.height ∧ t.view.toNat = vote.view.val ∧ t.highPqc = vote.highPqc ∧
        t.signer = vote.memberIndex.toNat)
      (ctxHeight : ctx.height = B.height) (signer : member.toNat = me)
      (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
        ∃ s, timeoutLog C H k s = some (a.view.val, a.message.hq.map Fin.val))
      (lockView : ∀ qc, lock = some qc → qc.fields.view ≤ t.view)
      (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
      (reservedView : ∀ r, reserved = some r → r.1 = t.view)
      (reservedEv : ∀ r, reserved = some r → Ev B D (.recorded r)) :
      Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t))
  | poolRestored (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool) (t : CompiledFormTcProgram.TimeoutVote)
      {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
      (rt : RecordedTimeout) (held : x.timeout = some rt)
      (bridge : ∀ qc, rt.highPqc = some qc → QcBridge (qcSetting B) core qc)
      (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32) (w : View)
      (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote CompiledVerifierProgram.Qc)
      (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView before after slot member w rt.highPqc sign = some vote)
      (view : w.val = rt.view.toNat)
      (asPooled : t.height = vote.height ∧ t.view.toNat = vote.view.val ∧ t.highPqc = vote.highPqc ∧
        t.signer = vote.memberIndex.toNat)
      (ctxHeight : after.height = core.height) (signer : member.toNat = me)
      (durable : CompiledTimeoutPool.RestoredDurable C H t) :
      Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t))
  | recordedRestored {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
      (rt : RecordedTimeout) (held : x.timeout = some rt)
      (bridge : ∀ qc, rt.highPqc = some qc → QcBridge (qcSetting B) core qc) :
      Ev B D (.recorded (rt.view, rt.highPqc))
  | recordedOwn (w : UInt64) (lock : Option CompiledVerifierProgram.Qc)
      (reserved : Option (UInt64 × Option CompiledVerifierProgram.Qc))
      (lockView : ∀ qc, lock = some qc → qc.fields.view ≤ w)
      (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
      (reservedView : ∀ r, reserved = some r → r.1 = w)
      (reservedEv : ∀ r, reserved = some r → Ev B D (.recorded r)) :
      Ev B D (.recorded (w, (reserved.map Prod.snd).getD lock))
  | lockStored (qc : CompiledVerifierProgram.Qc) (j : QcIn) (same : j.qc = toQC qc)
      (stored : (onQc j).lock ≠ j.lock) (route : Ev B D (.route j)) : Ev B D (.lock qc)
  | lockRestored {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
      (qc : CompiledVerifierProgram.Qc) (held : x.lock = some qc) (bridge : QcBridge (qcSetting B) core qc) :
      Ev B D (.lock qc)

/-- **Every piece of compiled evidence establishes its statement.** -/
theorem Ev.sound {B : Base C H} {D : Digests H} {g : Goal} (e : Ev B D g) : g.Sound B D := by
  induction e with
  | stepQc q i digest ok => exact .qc q i digest (fun v hh => (VerifierContracts.qcContract_ok _ q).mpr (ok v hh))
  | stepTc t i digest high full withHigh =>
    exact .tc t i digest high (fun f g => okOf (full f g)) (fun w g => okHighOf (withHigh w g))
  | stepFormedQc q d digest formed => exact .formedQc q d digest formed.sound
  | stepFormedTc t i digest _ ih => exact .formedTc t i digest ih
  | stepLookup d => exact .lookup d
  | @stepRestore r core x rin lockDigest lockBridge parentDigest highDigest highBridge same =>
    obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, setting⟩ := rin
    refine .restore r (fun d ins => ?_)
    simp only [CompiledCertCache.Inserts] at ins
    obtain ⟨-, -, which⟩ := ins
    rcases which with lock | par | high
    · obtain ⟨qc, held, rfl⟩ := lockDigest d lock
      exact CompiledJustify.good_of_sound D (RestoredRecordRules.qcSound (lockBridge qc held)
        (RestartSigning.restoredLockVerified (q := CompiledRecordCheck.projQc qc) tip (by simp [toRestore, held])))
    · -- the parent CommitQC is of the height below (`Spec.parent`), so its digest is good
      obtain ⟨qc, held, rfl⟩ := parentDigest d par
      refine CompiledJustify.good_of_height D (fun eq => ?_)
      have below := ((CompiledRecordCheck.decode_spec chk decoded).parent qc held).2.2.1
      have xh : x.height = B.height := (RestoredRecordRules.tip_height tip).trans setting
      have qh : qc.fields.height = x.height := (eq.trans same).trans xh.symm
      rw [qh] at below
      omega
    · obtain ⟨tc, held, rfl⟩ := highDigest d high
      have height : tc.height = (tcSetting B).height :=
        ((CompiledRecordCheck.decode_spec chk decoded).highTc tc held).1.trans
          ((RestoredRecordRules.tip_height tip).trans setting)
      exact CompiledJustify.good_of_sound D (RestoredRecordRules.tcSound (highBridge tc held)
        (RestoredRecordRules.highTcVerified tip (t := CompiledRecordCheck.projTc tc) (by simp [toRestore, held]))
        height)
  | cache c₀ cap ops _ ih =>
    exact CompiledJustify.covered_height (Q := qcOf B) (T := tcOf B) c₀ cap ops (fun o m => ih o m)
  | enteredOnTc t o enters c _ i digest high full withHigh observed tcHeight core ih =>
    exact .onTc o enters c ih i digest high (fun f => okOf (full f)) (fun w => okHighOf (withHigh w)) observed
      tcHeight core
  | enteredCheckJustify t p enters pos c _ i digest high full withHigh observed core ih =>
    exact .checkJustify p enters pos c ih i digest high (fun f => okOf (full f)) (fun w => okHighOf (withHigh w))
      observed core
  | enteredFormTc t _ ih => exact .formTc ih
  | routeWire j via c _ i digest ok observed core ih =>
    exact .wire via c ih i digest (fun v => (VerifierContracts.qcContract_ok _ _).mpr (ok v)) observed core
  | routeTimeout j via o passed same c _ i digest ok observed core ih =>
    exact .timeout via o passed same c ih i digest (fun v => (VerifierContracts.qcContract_ok _ _).mpr (ok v))
      observed core
  | routeTc j via t high _ ih => exact .tc via t high ih.sound
  | routeFormed j via formed => exact .formed via formed.sound
  | formedTc t me timeouts _ aggregate highTc view raw formedTc den ih =>
    exact CompiledTimeoutPool.formedReach (qcSetting B) (tcSetting B) D B.verify B.vreached B.signatureOrigin me
      ih formedTc den
  | reachFresh me n => exact .fresh n
  | reachStep me _ _ ihp ihs => exact .step ihp ihs
  | poolReceived me pool t i core inserts seen _ c _ call digest ok observed same ihLock ihCache =>
    exact .received pool t i core inserts seen (fun qc h l => (ihLock qc h l).1) c ihCache call digest
      (fun qc h v => (VerifierContracts.qcContract_ok _ _).mpr (ok qc h v)) observed same
  | poolOwn me pool t ctx slot member w lock reserved carried sign vote emitted selected asPooled ctxHeight
      signer logged lockView _ reservedView _ ihLock ihRes =>
    exact .own pool t ctx slot member w lock reserved carried sign vote emitted selected asPooled ctxHeight
      signer logged (fun qc h => ⟨(ihLock qc h).2, lockView qc h, (ihLock qc h).1⟩)
      (fun r h => ⟨reservedView r h, ihRes r h⟩)
  | @poolRestored me pool t core x rin rt held bridge before after slot member w sign vote emitted view asPooled
      ctxHeight signer durable =>
    obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, setting⟩ := rin
    obtain ⟨vh, vv, vq, vm⟩ := built_fields emitted
    have tview : t.view = rt.view := UInt64.toNat_inj.mp (asPooled.2.1.trans (by rw [vv]; exact view))
    have pooled : t.view = rt.view ∧ t.highPqc = rt.highPqc ∧ t.signer = me :=
      ⟨tview, asPooled.2.2.1.trans vq, asPooled.2.2.2.trans (by rw [vm]; exact signer)⟩
    exact RestoredRecordRules.restoredStep decoded tip pool t held bridge pooled
      (asPooled.1.trans (vh.trans ctxHeight)) setting durable
  | @recordedRestored core x rin rt held bridge =>
    obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, -⟩ := rin
    exact RestoredRecordRules.recordCarried decoded tip held bridge
  | recordedOwn w lock reserved lockView _ reservedView _ ihLock ihRes =>
    show CompiledTimeoutPool.RecordCarried H _
    intro qc carried
    show CompiledTimeoutPool.CarriedSound H w qc
    cases hr : reserved with
    | none =>
      simp only [hr, Option.map_none, Option.getD_none] at carried
      exact ⟨(ihLock qc carried).2, lockView qc carried, (ihLock qc carried).1⟩
    | some r =>
      simp only [hr, Option.map_some, Option.getD_some] at carried
      have rc : CompiledTimeoutPool.RecordCarried H r := ihRes r hr
      have cs := rc qc carried
      rw [reservedView r hr] at cs
      exact cs
  | lockStored qc j same stored _ ih =>
    have honest := CompiledJustify.learned ih stored
    have kind := (CompiledLearn.lock_rule j stored).1
    refine ⟨?_, ?_⟩
    · show HonestCertified H (VotePoolAgreement.event (toQC qc).fields)
      rw [← same]
      unfold VotePoolAgreement.event
      rw [kind]
      exact honest
    · have k : (toQC qc).fields.kind = .prepare := same ▸ kind
      exact k
  | @lockRestored core x rin qc held bridge =>
    obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, -⟩ := rin
    exact ⟨RestoredRecordRules.qcSound bridge
        (RestartSigning.restoredLockVerified (q := CompiledRecordCheck.projQc qc) tip (by simp [toRestore, held])),
      (RestoredRecordRules.restoredLockShape decoded tip held).1⟩

/-- One compiled cache operation (`CompiledJustify.Step` with compiled evidence). -/
abbrev CStep (B : Base C H) (D : Digests H) (o : Op) : Prop := Ev B D (.step o)

/-- **The cache of the height**: reset by `enter_height`, then compiled operations. -/
abbrev CCache (B : Base C H) (D : Digests H) (c : Cache) : Prop := Ev B D (.cache c)

/-- `on_verified_tc(t, _)` was entered: from `on_tc` or `check_justify` after
`verify_tc_cached` on a compiled cache, or from `try_form_tc`. -/
abbrev CEntered (B : Base C H) (D : Digests H) (t : Tc) : Prop := Ev B D (.entered t)

/-- What was checked before `on_qc(j.qc, j.via)` (`CompiledJustify.Route`), with compiled
evidence. -/
abbrev CRoute (B : Base C H) (D : Digests H) (j : QcIn) : Prop := Ev B D (.route j)

/-- **A locally formed TC**: the premises of `CompiledTimeoutPool.formedReach`, with a compiled
pool derivation. -/
abbrev FormedTc (B : Base C H) (D : Digests H) (t : Tc) : Prop := Ev B D (.formedTc t)

/-- `Core.timeouts` reached by the compiled writers (`CompiledTimeoutPool.Reach`). -/
abbrev CReach (B : Base C H) (D : Digests H) (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool) : Prop :=
  Ev B D (.reach me pool)

/-- The lock `Core.high_pqc` was stored by a routed `on_qc` call. -/
abbrev CLock (B : Base C H) (D : Digests H) (qc : CompiledVerifierProgram.Qc) : Prop := Ev B D (.lock qc)

/-- The safety record's `RecordedTimeout` `r` was restored from a record or stored by an earlier
`sign_timeout`. -/
abbrev CRecorded (B : Base C H) (D : Digests H) (r : UInt64 × Option CompiledVerifierProgram.Qc) : Prop :=
  Ev B D (.recorded r)

theorem CStep.step {B : Base C H} {D : Digests H} {o : Op} (s : CStep B D o) :
    CompiledJustify.Step D (qcOf B) (tcOf B) o := s.sound

theorem CCache.covered {B : Base C H} {D : Digests H} {c : Cache} (cache : CCache B D c) :
    Covered (Good D) c := cache.sound

theorem CEntered.stored {B : Base C H} {D : Digests H} {t : Tc} (e : CEntered B D t) :
    Stored D (qcOf B) (tcOf B) t := e.sound

theorem CRoute.route {B : Base C H} {D : Digests H} {j : QcIn} (r : CRoute B D j) :
    Route D (qcOf B) (tcOf B) j := r.sound

theorem FormedTc.sound {B : Base C H} {D : Digests H} {t : Tc} (f : FormedTc B D t) : TcSound H t :=
  Ev.sound f

theorem CReach.reach {B : Base C H} {D : Digests H} {me : Nat} {pool : CompiledTimeoutPoolProgram.Pool}
    (r : CReach B D me pool) :
    CompiledTimeoutPool.Reach (qcSetting B) (tcSetting B) D B.verify B.vreached me pool := r.sound

/-- **Lock soundness, derived**: a lock stored by a routed `on_qc` call is a sound QC. This is
`PoolStep.received.lockSound` and the soundness part of `PoolStep.own.lockOk`. -/
theorem CLock.sound {B : Base C H} {D : Digests H} {qc : CompiledVerifierProgram.Qc} (l : CLock B D qc) :
    QcSound H (toQC qc) := (Ev.sound l).1

/-- **Lock kind, derived**: a lock stored by `on_qc` (`CompiledLearn.lock_rule`) or restored from a
record (`RestoredRecordRules.restoredLockShape`) is a Prepare QC. This is the kind part of
`PoolStep.own.lockOk`. -/
theorem CLock.kind {B : Base C H} {D : Digests H} {qc : CompiledVerifierProgram.Qc} (l : CLock B D qc) :
    qc.fields.kind = .prepare := (Ev.sound l).2

/-- **`RecordCarried`, derived** for a reservation (`PoolStep.own.reservedOk`'s second part). -/
theorem CRecorded.carried {B : Base C H} {D : Digests H} {r : UInt64 × Option CompiledVerifierProgram.Qc}
    (e : CRecorded B D r) : CompiledTimeoutPool.RecordCarried H r := Ev.sound e

/-- One write of `Core.high_tc` (`OwnProposalJustified.Write`), by writer. -/
inductive CWrite (B : Base C H) (D : Digests H) : Option Tc → Option Tc → Prop where
  | verified (old : Option Tc) (t : Tc) (entered : CEntered B D t) :
      CWrite B D old (if newerTc (old.map (·.head.view)) t.head.view then some t else old)
  /-- `restore_round`'s `high_tc.clone_from(&record.high_tc)` for a record it received
  (`RestoredRecordRules.restoredHighTcWrite`); `bridge` [obs] per certificate. -/
  | restore (old : Option Tc) {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord}
      (rin : RecordIn B core x)
      (bridge : ∀ tc, x.highTc = some tc → TcBridge (qcSetting B) (tcSetting B) core tc) :
      CWrite B D old (x.highTc.map (CompiledTcVerifier.denote C.members · true))
  | reset (old : Option Tc) : CWrite B D old none

inductive CWrites (B : Base C H) (D : Digests H) : Option Tc → Option Tc → Prop where
  | refl (a : Option Tc) : CWrites B D a a
  | step {a b c : Option Tc} (before : CWrites B D a b) (write : CWrite B D b c) : CWrites B D a c

theorem CWrite.write {B : Base C H} {D : Digests H} {a b : Option Tc} (w : CWrite B D a b) :
    Write D (qcOf B) (tcOf B) a b := by
  cases w with
  | verified t entered => exact .verified _ t entered.stored
  | restore rin bridge =>
    obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, setting⟩ := rin
    exact RestoredRecordRules.restoredHighTcWrite decoded tip bridge setting _
  | reset => exact .reset _

theorem CWrites.writes {B : Base C H} {D : Digests H} {a b : Option Tc} (w : CWrites B D a b) :
    Writes D (qcOf B) (tcOf B) a b := by
  induction w with
  | refl => exact .refl _
  | step _ write ih => exact .step ih write.write

/-- A TC head read from a value of `Core.high_tc` reached from `None` by compiled writes. -/
def CHead (B : Base C H) (D : Digests H) (tc : TcHead) : Prop :=
  ∃ high, CWrites B D none high ∧ high.map Tc.head = some tc

theorem CHead.sound {B : Base C H} {D : Digests H} {tc : TcHead} (h : CHead B D tc) : SoundHead H tc := by
  obtain ⟨high, writes, hh⟩ := h
  exact OwnProposalJustified.soundHead_of (OwnProposalJustified.highTc_sound writes.writes) tc hh

/-- `Sent` is monotone in the property of the TC heads. -/
theorem sent_mono {P P' : TcHead → Prop} (imp : ∀ tc, P tc → P' tc) {s : SendIn} (sent : Sent P s) :
    Sent P' s := by
  cases sent with
  | propose p b o decided blocked body justify frame keyed source =>
    exact .propose p b o decided blocked body justify frame keyed (fun tc h => imp tc (source tc h))
  | repropose r b o decided blocked body justify frame keyed source =>
    exact .repropose r b o decided blocked body justify frame keyed (fun tc h => imp tc (source tc h))
  | authored a j stored d taken origin b o decided blocked body justify frame gate source =>
    exact .authored a j stored d taken origin b o decided blocked body justify frame gate
      (fun tc h => imp tc (source tc h))
  | resend r me decided frame keyed rule =>
    exact .resend r me decided frame keyed (fun rcd h => (rule rcd h).mono imp)

/-- `SentDerived` is monotone in the property of the TC heads. -/
theorem sentDerived_mono {P P' : TcHead → Prop} (imp : ∀ tc, P tc → P' tc) {s : SendIn}
    (sent : SentDerived P s) : SentDerived P' s := by
  cases sent with
  | propose p b o decided blocked body justify frame store source =>
    exact .propose p b o decided blocked body justify frame store (fun tc h => imp tc (source tc h))
  | repropose r b o decided blocked body justify frame store source =>
    exact .repropose r b o decided blocked body justify frame store (fun tc h => imp tc (source tc h))
  | authored a j stored d taken origin b o decided blocked body justify frame st reach w calls view high
      source =>
    exact .authored a j stored d taken origin b o decided blocked body justify frame st reach w calls view
      high (fun tc h => imp tc (source tc h))
  | resend r me decided frame store rule =>
    exact .resend r me decided frame store (fun rec h => (rule rec h).mono imp)

/-- A held proposal stored by either caller of `accept_proposal`
(`OwnProposalGate.AcceptedDerived`) with compiled evidence. The own case is
`OwnProposalGate.SentDerived` (package `leader` part 2: `gate` and `keyed` derived from a
reachable build state and block store). -/
inductive CAccepted (B : Base C H) (D : Digests H) : Held → Prop where
  | received {p : ProposalIn} {h : Held} (acc : onProposalAccepts p = some h) (t : Tc)
      (head : p.justify = some t.head) (c : Cache) (cache : CCache B D c) (i : TcCall)
      (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → TcAccepts (qcSetting B) (tcSetting B) true t)
      (withHigh : i.withHigh = true → TcAccepts (qcSetting B) (tcSetting B) false t)
      (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height)
      (witness : CompiledJustify.WitnessCall D (tcOf B) p (verifyTcCached i c).2) : CAccepted B D h
  | own {s : SendIn} (sent : SentDerived (CHead B D) s) {v : UInt64} {j : Option TcHead} {bh : Nat}
      (acc : (sendProposal s).accepts = some (v, j, bh)) : CAccepted B D (accept v j bh)
  /-- Both heads at reservation are backed by verified evidence. In particular
  the alternate may differ from the one that prompted fresh work. -/
  | fresh {s : SendIn} {tc : TcHead} {a : CompiledJustifyProgram.Exclusion} {bh : Nat}
      (d : CompiledOwnProposalProgram.AuthoredIn)
      (authored : CompiledOwnProposalProgram.authoredAttachments d = some (s.body, some tc, some a))
      (high : tc.high.isSome = true) (prior : tc.view.toNat + 1 = d.view.toNat)
      (main : CHead B D tc)
      (other : ∀ x, d.alternate = some x → ∃ t : Tc, t.head = x.tc ∧
        TcAccepts (qcSetting B) (tcSetting B) true t)
      (acc : (sendProposal s).accepts = some (d.view, some tc, bh)) :
      CAccepted B D (accept d.view (CompiledJustifyProgram.required (some tc) (some a)) bh)
  /-- `resend_recorded_proposal` of the proposal of a record `restore_round` received: the
  premises of `SentDerived.resend` with its `rule` replaced by
  `RestoredRecordRules.resendRecorded_rule`. `link` [obs]: the `Recorded` it read is the
  record's proposal (`Core.safety` was set by `restore_round` and its proposal not replaced
  since); `bridge` [obs] per justification TC. -/
  | resendRestored {s : SendIn} (r : CompiledOwnProposalProgram.ResendIn) (me : CompiledOwnProposalProgram.Me)
      (decided : CompiledOwnProposalProgram.resendRecorded r = some (me, s.body, s.justify))
      (frame : s.view = r.view) (store : CompiledBuildState.StoreReach s.hash r.blocks)
      {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
      (link : r.recorded = x.proposal.map RestoredRecordRules.recordedOf)
      (ordinary : ∀ p, x.proposal = some p → p.exclusion = none)
      (bridge : ∀ p, x.proposal = some p → ∀ tc, p.justify = some tc → TcBridge (qcSetting B) (tcSetting B) core tc)
      {v : UInt64} {j : Option TcHead} {bh : Nat}
      (acc : (sendProposal s).accepts = some (v, j, bh)) : CAccepted B D (accept v j bh)
  /-- Resend with the exclusion of this signed proposal, irrespective of the
  current alternate. `link` projects the restored proposal's view, block and
  justification. The handoff of `recorded.exclusion` to `send_proposal` is
  observed separately from that projection in the reviewed MIR. The two
  verifier observations apply to the original attachments. -/
  | restoredFresh {s : SendIn} (r : CompiledOwnProposalProgram.ResendIn) (me : CompiledOwnProposalProgram.Me)
      (decided : CompiledOwnProposalProgram.resendRecorded r = some (me, s.body, s.justify))
      (frame : s.view = r.view) (store : CompiledBuildState.StoreReach s.hash r.blocks)
      {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
      (link : r.recorded = x.proposal.map RestoredRecordRules.recordedOf)
      {p : CompiledRecordCheck.RecordedProposal} (held : x.proposal = some p)
      {t a : CompiledTcVerifierProgram.TimeoutCert} (justify : p.justify = some t)
      (exclusion : p.exclusion = some a)
      (main : TcBridge (qcSetting B) (tcSetting B) core t)
      (other : TcBridge (qcSetting B) (tcSetting B) core a)
      {v : UInt64} {j : Option TcHead} {bh : Nat}
      (acc : (sendProposal s).accepts = some (v, j, bh)) :
      CAccepted B D (accept p.view (CompiledJustifyProgram.required
        (some (RestoredRecordRules.tcHead t)) (some (RestoredRecordRules.exclusionOf t a)))
        (RestoredRecordRules.recordedOf p).blockHash)

/-- **The resend rule of a restored proposal, derived**: `SentDerived.resend` with
`P = SoundHead H`, its `rule` from `RestoredRecordRules.resendRecorded_rule`. -/
theorem resendDerived {B : Base C H} {s : SendIn} (r : CompiledOwnProposalProgram.ResendIn)
    (me : CompiledOwnProposalProgram.Me)
    (decided : CompiledOwnProposalProgram.resendRecorded r = some (me, s.body, s.justify))
    (frame : s.view = r.view) (store : CompiledBuildState.StoreReach s.hash r.blocks)
    {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
    (link : r.recorded = x.proposal.map RestoredRecordRules.recordedOf)
    (ordinary : ∀ p, x.proposal = some p → p.exclusion = none)
    (bridge : ∀ p, x.proposal = some p → ∀ tc, p.justify = some tc → TcBridge (qcSetting B) (tcSetting B) core tc) :
    SentDerived (SoundHead H) s := by
  obtain ⟨⟨chk, frame', pOk, qOk, bytes, decoded⟩, tip, setting⟩ := rin
  exact .resend r me decided frame store
    (RestoredRecordRules.resendRecorded_rule (S := qcSetting B) (T := tcSetting B) decoded tip r link ordinary bridge setting)

theorem CAccepted.accepted {B : Base C H} {D : Digests H} {h : Held} (a : CAccepted B D h) :
    AcceptedDerived D (qcOf B) (tcOf B) h := by
  cases a with
  | received acc t head c cache i digest high full withHigh observed core witness =>
    exact .received acc t head c cache.covered i digest high (fun f => okOf (full f))
      (fun w => okHighOf (withHigh w)) observed core witness
  | own sent acc => exact .own (sentDerived_mono (fun _ ch => ch.sound) sent) acc
  | fresh d authored high prior main other acc =>
    refine .fresh (OwnProposalJustified.authored_override_sent authored high prior main.sound ?_) acc
    intro x slot
    obtain ⟨t, head, verified⟩ := other x slot
    exact ⟨t, head, VerifierContracts.tc_sound (qcSetting B) (tcSetting B) verified⟩
  | resendRestored r me decided frame store rin link ordinary bridge acc =>
    exact .own (resendDerived r me decided frame store rin link ordinary bridge) acc
  | restoredFresh r me decided frame store rin link held justify exclusion main other acc =>
    obtain ⟨⟨_, _, _, _, _, decoded⟩, tip, setting⟩ := rin
    have sent := RestoredRecordRules.restoredExclusion decoded tip held justify exclusion main other setting
    obtain ⟨rec, hash, _, read, view, key, body, cert⟩ := CompiledOwnProposal.resendRecorded_some decided
    rw [link, held, Option.map_some] at read
    cases Option.some.inj read
    obtain ⟨hv, hj, hb, _⟩ := CompiledOwnProposal.sendProposal_accepts acc
    rw [hv, frame, ← view, hj, cert, hb, CompiledBuildState.storeReach_keyed store _ _ body, ← key] at acc
    simp only [RestoredRecordRules.recordedOf, justify, Option.map_some] at acc
    exact .fresh sent acc

/-! ## 5. The two programs of `on_qc` -/

/-- The trace program's candidate of a QC. -/
def candOf (q : QC) : CommitSelection.Candidate := ⟨q.fields.view.toFin, q.fields.value⟩

def viaOf : Via → PqcVia
  | .wire => .wire
  | .timeout => .timeout
  | .tc => .tc
  | .formed => .formed

/-- **The projection** of one `on_qc` call's `CompiledLearnProgram.QcIn` to its
`CompiledSigningTraceProgram.LockInput`. -/
def toLock (j : QcIn) : LockInput :=
  ⟨j.qc.fields.kind == .commit, viaOf j.via, j.awaiting, j.height, j.qc.fields.height, candOf j.qc,
   j.lock.map candOf, j.verified⟩

/-- The trace program stores exactly when the learn program's guards pass and the QC raises
the lock. -/
theorem toLock_store_iff (j : QcIn) :
    lockExit (toLock j) = .store ↔ onQcGuard j = none ∧ raises j = true := by
  obtain ⟨via, ⟨⟨kind, inst, ep, height, view, value⟩, signers, sig⟩, aw, ht, lock, verified,
    _, _, _, _, _, _, _, _, _⟩ := j
  cases kind <;> cases aw <;> cases via <;> cases verified <;> cases lock <;>
    simp [lockExit, toLock, onQcGuard, raises, candOf, viaOf, UInt64.le_iff_toFin_le,
      UInt64.lt_iff_toFin_lt] <;>
    (repeat' split) <;> simp_all [Fin.lt_def, Fin.le_def] <;> omega

/-- **`lockExit (toLock j) = .store` iff the compiled `onQc j` changes the lock.** -/
theorem toLock_changed (j : QcIn) : lockExit (toLock j) = .store ↔ (onQc j).lock ≠ j.lock := by
  rw [toLock_store_iff]
  constructor
  · rintro ⟨guard, raised⟩ same
    have stored : (onQc j).lock = some j.qc := by
      show CompiledLearnProgram.onQcLock j = some j.qc
      simp only [CompiledLearnProgram.onQcLock, guard, raised, if_true]
    rw [stored] at same
    unfold raises at raised
    rw [← same] at raised
    simp at raised
  · intro changed
    obtain ⟨_, _, _, stored, above, _⟩ := CompiledLearn.lock_rule j changed
    have guard : onQcGuard j = none := by
      cases g : onQcGuard j with
      | none => rfl
      | some _ =>
        exfalso
        apply changed
        show CompiledLearnProgram.onQcLock j = j.lock
        unfold CompiledLearnProgram.onQcLock
        rw [g]
    refine ⟨guard, ?_⟩
    unfold raises
    cases hl : j.lock with
    | none => rfl
    | some l => simpa using above l hl

/-- **The stored candidate** is `j.qc`'s view and value: the trace program's lock after the
call is the learn program's, projected. -/
theorem toLock_high (j : QcIn) : lockHigh (toLock j) = (onQc j).lock.map candOf := by
  by_cases st : lockExit (toLock j) = .store
  · have ⟨guard, raised⟩ := (toLock_store_iff j).mp st
    have stored : (onQc j).lock = some j.qc := by
      show CompiledLearnProgram.onQcLock j = some j.qc
      simp only [CompiledLearnProgram.onQcLock, guard, raised, if_true]
    rw [stored]
    have hb : (lockExit (toLock j) == .store) = true := by rw [st]; rfl
    simp only [lockHigh, hb, if_true]
    rfl
  · have same : (onQc j).lock = j.lock := Classical.byContradiction fun ne => st ((toLock_changed j).mpr ne)
    rw [same]
    have hb : (lockExit (toLock j) == .store) = false := by
      cases h : lockExit (toLock j) <;> simp_all
    simp only [lockHigh, hb, Bool.false_eq_true, if_false]
    rfl

/-- The learn event of a storing call is `.learn` of `j.qc`'s view and value. -/
theorem toLock_event {j : QcIn} (st : lockExit (toLock j) = .store) :
    learnEvent (toLock j) = .learn j.qc.fields.view.toNat j.qc.fields.value := by
  simp only [learnEvent, if_pos st]
  rfl

/-! ### The view bound of an own timeout's lock

`PoolStep.own.lockOk` asks that the lock `sign_timeout(w)` reads has view `≤ w`. Its kind and
soundness are `CLock.kind`/`CLock.sound`. The view bound holds at every `sign_timeout` site of
a trace state that satisfies `Inv` (`lockView_of_inv`, from `site_ge`), and every state of a
trace from an entry satisfying `Inv` does (`vtrace_inv`). What `poolOwn` lacks is the link: the
pool step is the `timeout_insert` of a `VStep.timeout` of the run's trace, and the raw lock is
that state's lock candidate. -/

/-- Every state of a trace from a state satisfying the view invariant satisfies it. -/
theorem vtrace_inv {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat} {s : VState}
    {rel : List (Event × Nat)} (tr : VTrace base cut s₀ h n s rel) (inv₀ : Inv s₀) : Inv s := by
  induction tr with
  | start => exact inv₀
  | step _ st ih => exact (VStep.chain_inv ih st).2

/-- **The view bound from the view invariant**: at a `sign_timeout(siteArg site s.view x)` call
of a state `s` with `Inv s`, a raw lock whose candidate is the state's lock candidate (`high`)
has view `≤` the timeout's view. -/
theorem lockView_of_inv {s : VState} (inv : Inv s) {site : CompiledViewInvariantProgram.TimeoutSite} {x : View}
    (reach : CompiledViewInvariantProgram.siteReach site s.view x = true)
    {lock : Option CompiledVerifierProgram.Qc} (high : s.sig.high = lock.map (fun q => candOf (toQC q)))
    {t : CompiledFormTcProgram.TimeoutVote}
    (view : t.view.toNat = (CompiledViewInvariantProgram.siteArg site s.view x).val) :
    ∀ qc, lock = some qc → qc.fields.view ≤ t.view := by
  intro qc held
  have le := Fin.le_trans (inv (candOf (toQC qc)) (by rw [high, held]; rfl)) (site_ge site s.view x reach)
  have le' : qc.fields.view.toNat ≤ t.view.toNat := by
    rw [view]
    exact le
  exact UInt64.le_iff_toNat_le.mpr le'

/-! ## 6. Evidenced steps and traces -/

/-- **Evidence of a learn stretch**: when it stores, the `QcIn` of its `on_qc` call (projecting
to its `LockInput`) and a compiled route. -/
def LearnEv (B : Base C H) (D : Digests H) (i : LockInput) : Prop :=
  lockExit i = .store → ∃ j : QcIn, toLock j = i ∧ CRoute B D j

/-- **Evidence of a Prepare stretch** above view zero: the held proposal it prepares and how
it was stored. -/
def PrepareEv (B : Base C H) (D : Digests H) (controls : PrepareInput) (base : RecordInput)
    (c : PrepareReservation.Vote) : Prop :=
  c.view ≠ 0 → ∃ (h : Held) (lock : Option QC), CAccepted B D h ∧
    (prepareFromRecord controls base).proposal = some (h.view, h.bh) ∧
    (prepareFromRecord controls base).certified = certifiedResults (some h) lock

/-- `VStep` with evidence. `prepare` is `Neutral.prepare`; `other` is every other neutral
stretch (which writes no Prepare). -/
inductive EStep (B : Base C H) (D : Digests H) : VState → List (Event × List Event) → VState → Prop where
  | prepare (s : VState) (controls : PrepareInput) (base : RecordInput) (me : Nat)
      (c : PrepareReservation.Vote) (out : RecordResult) (log : List VoteEffect)
      (record : base.safety = s.sig.safety) (lock : base.high = s.sig.high)
      (fence : controls.timeout.map UInt64.toNat = s.sig.timeoutView.map Fin.val)
      (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
      (run : runPrepareCast controls base = some (out, log))
      (evidence : PrepareEv B D controls base c) :
      EStep B D s [(prepareEvent (s.sig.safety.bind (·.prepare)) c, out.vote.toList.map voteEvent)]
        ⟨{s.sig with safety := out.safety, mine := {s.sig.mine with prepare := out.vote.or s.sig.mine.prepare}},
         s.view⟩
  | other {s : VState} {e : Event} {out : List Event} {σ' : Sig} (n : Neutral s.sig e out σ')
      (notPrepare : ∀ w x, e ≠ .prepare w x) : EStep B D s [(e, out)] ⟨σ', s.view⟩
  | timeout (s : VState) (site : CompiledViewInvariantProgram.TimeoutSite) (x : View) (i : TimeoutInput)
      (tc : Option Nat) (aw : Bool)
      (reach : CompiledViewInvariantProgram.siteReach site s.view x = true)
      (viewObs : i.view = s.view)
      (floor : i.floor = s.sig.timeoutView)
      (source : i.source = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (advanced : i.advanced = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (prior : ∀ r, s.sig.safety = some r → i.prior.map reservedViews = r.timeout) :
      EStep B D s [(timeoutSegEvent i (CompiledViewInvariantProgram.siteArg site s.view x),
          releasedOf (timeoutRun i (CompiledViewInvariantProgram.siteArg site s.view x)))]
        ⟨(timeoutRun i (CompiledViewInvariantProgram.siteArg site s.view x)).foldl (sigApply tc) s.sig,
         timeoutNext i (CompiledViewInvariantProgram.siteArg site s.view x) aw s.view⟩
  | learn (s : VState) (i : LockInput) (high : i.high = s.sig.high) (route : i.via ≠ .tc)
      (evidence : LearnEv B D i) :
      EStep B D s (learnSegs i s.view) ⟨learnSig i s.view s.sig, learnNext i s.view⟩
  | verifiedTc (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
      (raw : CompiledTcVerifierProgram.TimeoutCert) (tc : Tc) (den : CompiledTcVerifier.Denotes C.members raw tc)
      (entered : CEntered B D tc) (link : TcRouteBound.TcLink raw t q)
      (route : ∀ i, q = some i → i.via = .tc)
      (high : ∀ i, q = some i → i.high = s.sig.high)
      (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
      (finite : t.val + 1 < 2 ^ 64)
      (evidence : ∀ i, q = some i → LearnEv B D i) :
      EStep B D s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩

theorem EStep.vstep {B : Base C H} {D : Digests H} {s s' : VState} {segs : List (Event × List Event)}
    (st : EStep B D s segs s') : VStep s segs s' := by
  cases st with
  | prepare controls base me c out log record lock fence calls run _ =>
    exact .neutral (.prepare _ controls base me c out log record lock fence calls run)
  | other n _ => exact .neutral n
  | timeout site x i tc aw reach viewObs floor source advanced prior =>
    exact .timeout _ site x i tc aw reach viewObs floor source advanced prior
  | learn i high route _ => exact .learn _ i high route
  | verifiedTc t q aw raw tc den entered link route high awStore finite _ =>
    exact TcRouteBound.verifiedTc_sound _ t q aw den entered.stored.sound link route high awStore finite

/-- `VTrace` with evidence. -/
inductive ETrace (B : Base C H) (D : Digests H) (base : Nat → Event) (cut : Nat) (s₀ : VState) :
    (Nat → Event) → Nat → VState → List (Event × Nat) → Prop where
  | start : ETrace B D base cut s₀ base cut s₀ []
  | step {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)}
      (prefixRun : ETrace B D base cut s₀ h n s rel) (st : EStep B D s segs s') :
      ETrace B D base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2

theorem ETrace.vtrace {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)}
    (tr : ETrace B D base cut s₀ h n s rel) : VTrace base cut s₀ h n s rel := by
  induction tr with
  | start => exact .start
  | step _ st ih => exact .step ih st.vstep

/-! ## 7. Recovering the evidence from an event index -/

/-- A `.learn v x` event was written by a storing `on_qc` call with its evidence. -/
def LearnedBy (B : Base C H) (D : Digests H) (v : Nat) (x : Value) : Prop :=
  ∃ i : LockInput, LearnEv B D i ∧ lockExit i = .store ∧ i.candidate.view.val = v ∧ i.candidate.value = x

/-- A `.prepare (w + 1) x` event was written by a compiled Prepare stretch with its
evidence. -/
def PreparedBy (B : Base C H) (D : Digests H) (w : Nat) (x : Value) : Prop :=
  ∃ (controls : PrepareInput) (base : RecordInput) (me : Nat) (c : PrepareReservation.Vote),
    (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c] ∧
    PrepareEv B D controls base c ∧ c.view.toNat = w + 1 ∧ c.value = x

/-- Every learn and Prepare event of a stream carries compiled evidence. -/
structure Evidenced (B : Base C H) (D : Digests H) (g : Nat → Event) : Prop where
  learn : ∀ t v x, g t = .learn v x → LearnedBy B D v x
  prepare : ∀ t w x, g t = .prepare (w + 1) x → PreparedBy B D w x

theorem evidenced_idle (B : Base C H) (D : Digests H) : Evidenced B D (fun _ => .idle) :=
  ⟨fun _ _ _ h => (by cases h), fun _ _ _ h => (by cases h)⟩

/-- The durable prefix of an evidenced stream is evidenced. -/
theorem Evidenced.lost {B : Base C H} {D : Digests H} {g : Nat → Event} (e : Evidenced B D g) (d : Nat) :
    Evidenced B D (RestartSigning.lost g d) := by
  constructor
  · intro t v x ev
    unfold RestartSigning.lost at ev
    split at ev
    · exact e.learn t v x ev
    · cases ev
  · intro t w x ev
    unfold RestartSigning.lost at ev
    split at ev
    · exact e.prepare t w x ev
    · cases ev

theorem extend_event (h : Nat → Event) (n : Nat) (rel : List (Event × Nat))
    (segs : List (Event × List Event)) (t : Nat) :
    (extend h n rel segs).1 t = h t ∨ (extend h n rel segs).1 t ∈ segs.map Prod.fst ∨
      (extend h n rel segs).1 t = .idle := by
  induction segs generalizing h n rel with
  | nil => exact Or.inl rfl
  | cons s rest ih =>
    obtain ⟨e, out⟩ := s
    show (extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest).1 t = h t ∨
      (extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest).1 t ∈ ((e, out) :: rest).map Prod.fst ∨
      (extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest).1 t = .idle
    rcases ih (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) with eq | mem | idle
    · rw [eq]
      unfold appendAt
      split
      · exact Or.inl rfl
      · split
        · exact Or.inr (Or.inl (by simp))
        · exact Or.inr (Or.inr rfl)
    · exact Or.inr (Or.inl (List.mem_cons_of_mem _ mem))
    · exact Or.inr (Or.inr idle)

theorem neutral_not_learn {σ σ' : Sig} {e : Event} {out : List Event} (n : Neutral σ e out σ')
    (v : Nat) (x : Value) : e ≠ .learn v x := by
  cases n with
  | prepare controls base me c out log record lock fence calls run =>
    unfold prepareEvent
    split <;> simp
  | commit => simp
  | persist => simp
  | proposal => simp
  | resendPrepare => simp
  | resendCommit => simp
  | rebroadcast => simp

theorem timeoutSegEvent_not (i : TimeoutInput) (w : View) :
    (∀ v x, timeoutSegEvent i w ≠ .learn v x) ∧ (∀ v x, timeoutSegEvent i w ≠ .prepare v x) := by
  unfold timeoutSegEvent timeoutEvent
  constructor <;> intro v x <;> split <;> simp

theorem learnEvent_cases (i : LockInput) (e : Event) (h : learnEvent i = e) :
    e = .idle ∨ (lockExit i = .store ∧ e = .learn i.candidate.view.val i.candidate.value) := by
  unfold learnEvent at h
  split at h
  · exact Or.inr ⟨by assumption, h.symm⟩
  · exact Or.inl h.symm

theorem learnEvent_evidence {B : Base C H} {D : Digests H} {i : LockInput} (ev : LearnEv B D i) {e : Event}
    (h : learnEvent i = e) :
    (∀ v x, e = .learn v x → LearnedBy B D v x) ∧ (∀ w x, e = .prepare (w + 1) x → PreparedBy B D w x) := by
  rcases learnEvent_cases i e h with rfl | ⟨st, rfl⟩
  · exact ⟨fun _ _ h => (by cases h), fun _ _ h => (by cases h)⟩
  · refine ⟨fun v x hl => ?_, fun _ _ h => (by cases h)⟩
    cases hl
    exact ⟨i, ev, st, rfl, rfl⟩

/-- The events an evidenced step writes carry their evidence. -/
theorem EStep.events {B : Base C H} {D : Digests H} {s s' : VState} {segs : List (Event × List Event)}
    (st : EStep B D s segs s') :
    ∀ e ∈ segs.map Prod.fst,
      (∀ v x, e = .learn v x → LearnedBy B D v x) ∧ (∀ w x, e = .prepare (w + 1) x → PreparedBy B D w x) := by
  cases st with
  | prepare controls base me c out log record lock fence calls run evidence =>
    intro e mem
    simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
    subst mem
    unfold prepareEvent
    split
    · exact ⟨fun _ _ h => (by cases h), fun _ _ h => (by cases h)⟩
    · refine ⟨fun _ _ h => (by cases h), fun w x h => ?_⟩
      injection h with hv hx
      exact ⟨controls, base, me, c, calls, evidence, hv, hx⟩
  | other n notPrepare =>
    intro e mem
    simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
    subst mem
    exact ⟨fun v x h => absurd h (neutral_not_learn n v x), fun w x h => absurd h (notPrepare (w + 1) x)⟩
  | timeout site x i tc aw reach viewObs floor source advanced prior =>
    intro e mem
    simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
    subst mem
    have nt := timeoutSegEvent_not i (CompiledViewInvariantProgram.siteArg site s.view x)
    exact ⟨fun v x h => absurd h (nt.1 v x), fun w x h => absurd h (nt.2 (w + 1) x)⟩
  | learn i high route evidence =>
    intro e mem
    unfold learnSegs at mem
    simp only [List.map_cons, List.mem_cons] at mem
    rcases mem with rfl | mem
    · exact learnEvent_evidence evidence rfl
    · split at mem
      · simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
        subst mem
        exact ⟨fun _ _ h => (by cases h), fun _ _ h => (by cases h)⟩
      · simp at mem
  | verifiedTc t q aw raw tc den entered link route high awStore finite evidence =>
    intro e mem
    unfold tcSegs at mem
    rw [List.map_append, List.mem_append] at mem
    rcases mem with mem | mem
    · cases q with
      | none => simp at mem
      | some i =>
        simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
        subst mem
        exact learnEvent_evidence (evidence i rfl) rfl
    · split at mem
      · simp only [List.map_cons, List.map_nil, List.mem_singleton] at mem
        subst mem
        exact ⟨fun _ _ h => (by cases h), fun _ _ h => (by cases h)⟩
      · simp at mem

/-- **Evidence from an event index.** Every learn and Prepare event of an evidenced trace from
an evidenced base carries compiled evidence. -/
theorem ETrace.evidenced {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)} (prior : Evidenced B D base)
    (tr : ETrace B D base cut s₀ h n s rel) : Evidenced B D h := by
  induction tr with
  | start => exact prior
  | @step h n s s' rel segs _ st ih =>
    have key := st.events
    constructor
    · intro t v x ev
      rcases extend_event h n rel segs t with eq | mem | idle
      · exact ih.learn t v x (eq ▸ ev)
      · exact (key _ mem).1 v x ev
      · rw [ev] at idle
        cases idle
    · intro t w x ev
      rcases extend_event h n rel segs t with eq | mem | idle
      · exact ih.prepare t w x (eq ▸ ev)
      · exact (key _ mem).2 w x ev
      · rw [ev] at idle
        cases idle

/-! ## 8. From evidence to the certificate rules -/

/-- **`learned` for one evidenced learn event**: `VerifierContracts.learned` on the compiled
contracts of the derived settings. -/
theorem LearnedBy.honest {B : Base C H} {D : Digests H} {v : Nat} {x : Value} (lb : LearnedBy B D v x) :
    HonestPrepareQC H v x := by
  obtain ⟨i, ev, st, hv, hx⟩ := lb
  obtain ⟨j, rfl, route⟩ := ev st
  have honest := VerifierContracts.learned (qcSetting B) (tcSetting B) route.route ((toLock_changed j).mp st)
  subst hv hx
  exact honest

/-- `try_prepare` emitted its cast exactly for the candidate `preparePrefix` chose. -/
theorem prefix_of_calls {i : PrepareInput} {me : Nat} {c : PrepareReservation.Vote}
    (calls : (prepareStep i).calls = [.persist, .cast me c]) : preparePrefix i = some (me, c) := by
  unfold prepareStep at calls
  cases hp : preparePrefix i with
  | none => simp [hp] at calls
  | some mc =>
    obtain ⟨me', c'⟩ := mc
    simp only [hp] at calls
    split at calls
    · simp at calls
    · simp only [List.cons.injEq] at calls
      obtain ⟨_, hcast, _⟩ := calls
      injection hcast with hme hc
      subst hme
      obtain ⟨cv, ⟨cb, cr⟩⟩ := c'
      simp only [prepareCastValue] at hc
      rw [← hc]

/-- **`justified` for one evidenced Prepare event**: `OwnProposalJustified.justified_event`
on the compiled contracts of the derived settings. -/
theorem PreparedBy.justified {B : Base C H} {D : Digests H} {w : Nat} {x : Value} (pb : PreparedBy B D w x)
    {p t : Nat} (ev : H.events p t = .prepare (w + 1) x) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → x = y ∨ HonestOverride H w u y.blockHash := by
  obtain ⟨controls, base, me, c, calls, evidence, hv, hx⟩ := pb
  have pos : c.view ≠ 0 := by
    intro z
    rw [z] at hv
    simp at hv
  obtain ⟨h, lock, acc, held, certified⟩ := evidence pos
  have chosen := prefix_of_calls calls
  obtain ⟨cv, _, _⟩ := CompiledJustify.prepare_value chosen held certified
  exact OwnProposalGate.justified_event_derived acc.accepted (by rw [← cv]; exact hv) chosen held certified hx ev

/-! ## 9. Runs and the compiled history -/

/-- A stream is the prefix-closed stream of evidenced traces from one entry. -/
def Traced (B : Base C H) (D : Digests H) (base : Nat → Event) (cut : Nat) (s₀ : VState) (g : Nat → Event) :
    Prop :=
  ∀ N, ∃ h n s rel, ETrace B D base cut s₀ h n s rel ∧ ∀ t < N, h t = g t

/-- The idle stream follows the signer rule. -/
theorem idle_follows : Signer.Follows (fun _ => Event.idle) := fun _ => trivial

/-- With no record taken, the compiled entry's state matches the idle stream at index 0
(`EntryCases.unrestored_sig`, `fresh_start`). -/
theorem unrestored_matches (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat)
    (σ : Sig) (none : (CompiledEnter.taken i c t).2.2 = none) :
    Matches (fun _ => .idle) 0 ((CompiledEnter.steps i c t).foldl (SigningTraceEntry.entryWrite
      (CompiledEnter.selected i c t).2.2 (CompiledEnter.selected i c t).2.1 other) σ) := by
  rw [EntryCases.unrestored_sig i c t other σ none]
  exact fresh_start _ (SigningTraceEntry.selected_clean _ _ _)

/-- With no record taken, the compiled entry's state satisfies the view invariant
(`EntryCases.unrestored_sig`, `inv_fresh`). -/
theorem unrestored_inv (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat)
    (σ : Sig) (none : (CompiledEnter.taken i c t).2.2 = none) :
    Inv ⟨(CompiledEnter.steps i c t).foldl (SigningTraceEntry.entryWrite (CompiledEnter.selected i c t).2.2
      (CompiledEnter.selected i c t).2.1 other) σ, 0⟩ := by
  show Inv ⟨_, 0⟩
  rw [EntryCases.unrestored_sig i c t other σ none]
  exact inv_fresh _

/-- The entry of one key's run at this height. -/
inductive Entry (B : Base C H) (D : Digests H) : (Nat → Event) → Nat → VState → Prop where
  /-- **The compiled entry that takes no record**: the compiled `take_restore` returned none
  (no record due, a halting entry, or an unclaimed record; `EntryCases.cases`). -/
  | fresh (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat) (σ : Sig)
      (none : (CompiledEnter.taken i c t).2.2 = none) :
      Entry B D (fun _ => .idle) 0
        ⟨(CompiledEnter.steps i c t).foldl (SigningTraceEntry.entryWrite (CompiledEnter.selected i c t).2.2
          (CompiledEnter.selected i c t).2.1 other) σ, 0⟩
  /-- **The compiled restored entry** of `RestoredViewInvariant.entered_restored_follows`, after a
  crash of a pre-crash compiled run `raw` (itself from an `Entry`, so restarts nest). The base is
  the durable prefix `lost raw d`. The record is the one the compiled `take_restore` returned
  (`found`), naming the decoded `SafetyRecord` `denote record` (`slots`, **[P]**), whose tip
  check is the compiled `record_matches_tip` (`tipLink`, **[obs]**) at the run's height
  (`setting`, **[obs]**); `restore_round` reads it through the compiled projection
  `EntryCases.recOf` with the signals the compiled entry passes (`EntryCases.entrySignals`). -/
  | restored {base₀ : Nat → Event} {cut₀ : Nat} {s₀₀ : VState} (pre : Entry B D base₀ cut₀ s₀₀)
      (raw : Nat → Event) (preRun : Traced B D base₀ cut₀ s₀₀ raw)
      (d : Nat) (R : RecordImage) (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
      {α : Type} (env : CompiledEnter.Recovery α) (record : CompiledEnter.Record)
      (found : (CompiledEnter.taken i c t).2.2 = some record)
      (core : CompiledRestore.CoreView SafetyRecord) (denote : CompiledEnter.Record → SafetyRecord)
      (slots : ∀ k ∈ i.probe.rawKeys, ∀ r, k.restore = some r → EntryCases.Slot denote r)
      (tipLink : i.matchesTip record = CompiledRestore.matchesTip core (toRestore (denote record)))
      (setting : core.height = B.height)
      (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig) (call : RecordInput)
      (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
      (sign : TimeoutSignerArgs → Option Nat)
      (sum : RestartSigning.Summarises raw d R
        (CompiledRestoreView.timeoutViewAfter (EntryCases.recOf (denote record))))
      (reads : CompiledRestoreView.Reads (EntryCases.recOf (denote record)) (EntryCases.entrySignals i c t env record))
      (images : CompiledRestoreView.Images R (EntryCases.recOf (denote record))) :
      Entry B D (RestartSigning.lost raw d) d
        (RestoredViewInvariant.restoredEntry same topo conflict key other σ₀ call before after slot member
          sign R (EntryCases.recOf (denote record)) (EntryCases.entrySignals i c t env record))
  /-- The entry of `CompiledViewInvariant.follows'`, with evidence for the earlier events. -/
  | general (base : Nat → Event) (cut : Nat) (s₀ : VState) (initial : Signer.Follows base)
      (entry : Matches base cut s₀.sig) (inv₀ : Inv s₀) (prior : Evidenced B D base) :
      Entry B D base cut s₀

theorem before_agree {g h : Nat → Event} {N : Nat} (agree : ∀ t < N, h t = g t) :
    ∀ t, t ≤ N → Signer.before h t = Signer.before g t
  | 0, _ => rfl
  | t + 1, le => by
    simp only [Signer.before]
    rw [before_agree agree t (by omega), agree t (by omega)]

/-- A prefix-closed stream of traces that all follow the signer rule and carry evidence follows
the rule and carries evidence. -/
theorem traced_sound {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    {g : Nat → Event}
    (fol : ∀ h n s rel, ETrace B D base cut s₀ h n s rel → Signer.Follows h) (prior : Evidenced B D base)
    (traces : Traced B D base cut s₀ g) : Signer.Follows g ∧ Evidenced B D g := by
  refine ⟨fun t => ?_, ⟨fun t v x ev => ?_, fun t w x ev => ?_⟩⟩
  · obtain ⟨h, n, s, rel, tr, agree⟩ := traces (t + 1)
    have f := fol h n s rel tr t
    rw [before_agree agree t (by omega), agree t (by omega)] at f
    exact f
  · obtain ⟨h, n, s, rel, tr, agree⟩ := traces (t + 1)
    exact (tr.evidenced prior).learn t v x ((agree t (by omega)).trans ev)
  · obtain ⟨h, n, s, rel, tr, agree⟩ := traces (t + 1)
    exact (tr.evidenced prior).prepare t w x ((agree t (by omega)).trans ev)

/-- **Every entry is sound**: every evidenced trace from it follows the signer rule, and its
base events carry evidence. -/
theorem Entry.sound {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    (e : Entry B D base cut s₀) :
    (∀ h n s rel, ETrace B D base cut s₀ h n s rel → Signer.Follows h) ∧ Evidenced B D base := by
  induction e with
  | fresh i c t other σ none =>
    exact ⟨fun _ _ _ _ tr => (follows' idle_follows (unrestored_matches i c t other σ none)
      (unrestored_inv i c t other σ none) tr.vtrace).1, evidenced_idle B D⟩
  | restored pre raw preRun d R i c t env record found core denote slots tipLink setting same topo conflict key
      other σ₀ call before after slot member sign sum reads images ih =>
    have pr := traced_sound ih.1 ih.2 preRun
    exact ⟨fun _ _ _ _ tr => (RestoredViewInvariant.entered_restored_follows same topo conflict key other σ₀
      call before after slot member sign pr.1 sum reads images (EntryCases.entrySignals_matches env found)
      (EntryCases.entrySignals_signer env found) (EntryCases.entrySignals_oldView i c t env record) tr.vtrace).1,
      pr.2.lost d⟩
  | general _ _ _ initial entry inv₀ prior =>
    exact ⟨fun _ _ _ _ tr => (follows' initial entry inv₀ tr.vtrace).1, prior⟩

/-- **One honest key's history is a compiled run** (prefix-closed): from one entry, for every
`N` an evidenced trace whose stream agrees with the history below `N`. -/
def Run (B : Base C H) (D : Digests H) (g : Nat → Event) : Prop :=
  ∃ base cut s₀, Entry B D base cut s₀ ∧ Traced B D base cut s₀ g

theorem Run.sound {B : Base C H} {D : Digests H} {g : Nat → Event} (r : Run B D g) :
    Signer.Follows g ∧ Evidenced B D g := by
  obtain ⟨base, cut, s₀, entry, traces⟩ := r
  exact traced_sound entry.sound.1 entry.sound.2 traces

theorem Run.follows {B : Base C H} {D : Digests H} {g : Nat → Event} (r : Run B D g) : Signer.Follows g :=
  r.sound.1

theorem Run.evidenced {B : Base C H} {D : Digests H} {g : Nat → Event} (r : Run B D g) : Evidenced B D g :=
  r.sound.2

/-- **The compiled history.** For every honest key `p`, `H.events p` is the event stream of a
compiled run at this height with its evidence, under the settings `base` (with
`recorded`/`timeoutRecorded` derived) and the certificate digests `digests` ([crypto]
`Digests.binding` and `Digests.commits`; [obs] `Digests.height`, the runs' height, which
`stepRestore` and `poolReceived` equate with `base.height`). -/
structure Compiled (C : Committee) (H : History C) where
  base : Base C H
  digests : Digests H
  run : ∀ p, C.Honest p → Run base digests (H.events p)

/-- **`HonestMemberRules` from the compiled history.** Received proposals
include both TC verifier calls. The own-proposal model covers ordinary
proposals only. -/
theorem rules (K : Compiled C H) : HonestMemberRules H where
  signing p honest := (K.run p honest).follows
  learned p honest t v x ev := ((K.run p honest).evidenced.learn t v x ev).honest
  justified p honest t w x ev := ((K.run p honest).evidenced.prepare t w x ev).justified ev

end Sumeragi.CompiledRules
