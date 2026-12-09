import Sumeragi.CompiledTimeoutPool
import Sumeragi.CompiledViewInvariant

/-! # The TC route's view bound

`CompiledViewInvariant.VStep.verifiedTc` models `on_verified_tc(tc, _)` from its
`on_qc(tc.high_pqc, Tc)` call to its `advance_to(tc.view + 1, true)` with abstract inputs
`t : View` (`tc.view`) and `q : Option LockInput` (the `on_qc` input built from
`tc.high_pqc`), and takes the premise `qcBound : ∀ i, q = some i → i.candidate.view ≤ t`.
This module links those inputs to a raw TC (`TcLink`) and derives the bound for every TC
that reaches `on_verified_tc`.

The translator `sumeragi_timeout_pool_mir.py` checks, by reusing the reviewed templates of
`sumeragi_learn_mir.py` and `sumeragi_form_tc_mir.py`, that the only callers of
`on_verified_tc` are `on_tc` (after `verify_tc_cached(&tc)`), `check_justify` (the proposal's
justify TC, after `justify_defect`'s `verify_tc_cached`) and `try_form_tc` (the TC it formed),
and that `on_verified_tc` reads `tc.high_pqc` and `tc.view` of its parameter, which it never
writes.

* `accepted_bounded`: a TC the compiled `verify_tc_inner` accepted, either `check_high_qc`.
* `formed_bounded`: a TC `try_form_tc` formed from a reachable pool (`CompiledTimeoutPool.Reach`).
* `sound_bounded`: any TC denoting a `TcSound` certificate, which is what `on_tc` and
  `check_justify` establish for a cache hit as well (`CompiledJustify.onTc_sound`, `Route.tc`).
* `verifiedTc_accepted`, `verifiedTc_formed`, `verifiedTc_sound`: `VStep.verifiedTc` without
  the `qcBound` argument. -/
namespace Sumeragi.TcRouteBound

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledFormTcProgram CompiledTimeoutPoolProgram
open CompiledVerifier CompiledTcVerifier VerifierContracts CompiledFormTc CompiledTimeoutPool
open CompiledJustify (Tc TcSound Digests)
open CompiledSigningTraceProgram (LockInput LockExit PqcVia lockExit)
open CompiledViewInvariant (VState VStep tcSegs tcSig tcView)
open SigningRefinement (View)

/-- The attached QC of a raw TC is at a view not above the TC's. -/
def TcBounded (raw : CompiledTcVerifierProgram.TimeoutCert) : Prop :=
  ∀ qc, raw.highPqc = some qc → qc.fields.view ≤ raw.view

/-- **(a) A TC the compiled `verify_tc_inner` accepted** (`verify_tc` or
`verify_tc_with_verified_high_qc`): the attached QC is at `max_hq`, and every entry's `hq` is
at most the view. -/
theorem accepted_bounded {v : Verifier} {agg : Aggregate} {multi : MultiAggregate}
    {tmo : TmoArgs → List UInt8} {raw : CompiledTcVerifierProgram.TimeoutCert} {b : Bool}
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) : TcBounded raw := by
  intro qc hq
  obtain ⟨_, _, _, _, g, l, sc, hc, _⟩ := verifyTcInner_ok ok
  obtain ⟨_, _, _, hqs, _, _⟩ := scan_ok sc
  rcases highCheck_ok hc with ⟨_, none⟩ | ⟨m, qc', some, hp, _, _, _, _, _, view, _⟩
  · rw [none] at hq
    cases hq
  · rw [hp] at hq
    cases hq
    obtain ⟨_, e, me, he⟩ := maxHq_some some
    rw [view]
    exact hqs e me m he

/-- **(b) A TC `try_form_tc` formed from a reachable pool**: its attached QC is the first kept
timeout's, whose carried QC is not above its view (`PoolOk`), which is the TC's view. -/
theorem formed_bounded {C : Committee} {H : History C} (S : QcSetting C H) (T : TcSetting C H S)
    (D : Digests H) (verify : Verify) (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat)
    {timeouts : Pool} (reach : Reach S T D verify vreached me timeouts)
    {members : List Nat} {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc members aggregate highTc timeouts view = some raw) : TcBounded raw := by
  intro qc hq
  obtain ⟨first, _, enough, rows, _, _, _, _, rView, _, rHigh⟩ := formTc_some (tryFormTc_some formedTc)
  obtain ⟨same, nd, _⟩ := seenRows_ok rows
  obtain ⟨_, cMem, _, _⟩ := chosen_facts enough nd
  rw [rHigh] at hq
  cases hc : chosen members.length (sameView timeouts view) with
  | nil =>
    rw [hc] at hq
    cases hq
  | cons h rest =>
    rw [hc] at hq
    have hh : h.highPqc = some qc := hq
    have hMem : h ∈ sameView timeouts view := cMem h (by rw [hc]; exact List.mem_cons_self ..)
    obtain ⟨_, carried, _⟩ := reach_ok S T D verify vreached me reach h (mem_sameView hMem).1
    rw [rView, ← (same h hMem).2.2.2.2]
    exact (carried qc hh).2.1

/-- **Any TC denoting a sound certificate**: `HonestTimeoutCert.attained` bounds the attached
view by the TC's view. -/
theorem sound_bounded {C : Committee} {H : History C} {raw : CompiledTcVerifierProgram.TimeoutCert}
    {t : Tc} (den : Denotes C.members raw t) (sound : TcSound H t) : TcBounded raw := by
  intro qc hq
  obtain ⟨htc, hhigh⟩ := sound
  obtain ⟨p, _, eq, le⟩ := htc.attained
  have hf := high_fst den
  rw [← hhigh, hq] at hf
  rw [hf] at eq
  have r : Signer.rank (Option.map (fun qc => qc.fields.view.toNat) (some qc)) = qc.fields.view.toNat + 1 := rfl
  have hv : t.head.view.toNat = raw.view.toNat := by rw [den.2.1]
  rw [UInt64.le_iff_toNat_le]
  omega

/-! ## The link to `VStep.verifiedTc` -/

/-- `VStep.verifiedTc`'s inputs are those of the raw TC `on_verified_tc` received: `t` is
`tc.view` (bb10, bb12: `copy (_2.3: u64)`), and `q` is the `on_qc` input built from
`tc.high_pqc` (bb7–bb9), whose candidate is that QC's view. -/
def TcLink (raw : CompiledTcVerifierProgram.TimeoutCert) (t : View) (q : Option LockInput) : Prop :=
  t.val = raw.view.toNat ∧
    ∀ i, q = some i → ∃ qc, raw.highPqc = some qc ∧ i.candidate.view.val = qc.fields.view.toNat

/-- **`qcBound` from a bounded TC.** -/
theorem qcBound_of {raw : CompiledTcVerifierProgram.TimeoutCert} {t : View} {q : Option LockInput}
    (link : TcLink raw t q) (bounded : TcBounded raw) : ∀ i, q = some i → i.candidate.view ≤ t := by
  intro i hi
  obtain ⟨qc, hq, hv⟩ := link.2 i hi
  have le := UInt64.le_iff_toNat_le.mp (bounded qc hq)
  exact Fin.le_def.mpr (by rw [hv, link.1]; exact le)

/-- `VStep.verifiedTc` from a bounded linked TC. -/
theorem verifiedTc_bounded (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
    {raw : CompiledTcVerifierProgram.TimeoutCert} (link : TcLink raw t q) (bounded : TcBounded raw)
    (route : ∀ i, q = some i → i.via = .tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
    (finite : t.val + 1 < 2 ^ 64) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  .verifiedTc s t q aw route high (qcBound_of link bounded) awStore finite

/-- **`VStep.verifiedTc` for a TC the compiled `verify_tc_inner` accepted**, no `qcBound`. -/
theorem verifiedTc_accepted (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
    {v : Verifier} {agg : Aggregate} {multi : MultiAggregate} {tmo : TmoArgs → List UInt8}
    {raw : CompiledTcVerifierProgram.TimeoutCert} {b : Bool}
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) (link : TcLink raw t q)
    (route : ∀ i, q = some i → i.via = .tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
    (finite : t.val + 1 < 2 ^ 64) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  verifiedTc_bounded s t q aw link (accepted_bounded ok) route high awStore finite

/-- **`VStep.verifiedTc` for a TC `try_form_tc` formed from a reachable pool**, no `qcBound`. -/
theorem verifiedTc_formed {C : Committee} {H : History C} (S : QcSetting C H) (T : TcSetting C H S)
    (D : Digests H) (verify : Verify) (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat)
    (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
    {timeouts : Pool} (reach : Reach S T D verify vreached me timeouts)
    {members : List Nat} {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc members aggregate highTc timeouts view = some raw) (link : TcLink raw t q)
    (route : ∀ i, q = some i → i.via = .tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
    (finite : t.val + 1 < 2 ^ 64) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  verifiedTc_bounded s t q aw link (formed_bounded S T D verify vreached me reach formedTc) route high
    awStore finite

/-- **`VStep.verifiedTc` for a TC denoting a sound certificate** (any of the three callers),
no `qcBound`. -/
theorem verifiedTc_sound {C : Committee} {H : History C} (s : VState) (t : View) (q : Option LockInput)
    (aw : Bool) {raw : CompiledTcVerifierProgram.TimeoutCert} {tc : Tc}
    (den : Denotes C.members raw tc) (sound : TcSound H tc) (link : TcLink raw t q)
    (route : ∀ i, q = some i → i.via = .tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
    (finite : t.val + 1 < 2 ^ 64) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  verifiedTc_bounded s t q aw link (sound_bounded den sound) route high awStore finite

end Sumeragi.TcRouteBound
