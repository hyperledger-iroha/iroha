import Sumeragi.TcRouteBound
import Sumeragi.CompiledFormTcWitness

/-! # The timeout pool on the witness history

`CompiledFormTcWitness`'s four validators, with the pool reached by compiled writes: from the
fresh pool `vec![None; 4]`, three `on_timeout` calls (keys 0, 1 and 2, each received at height
5 with an empty slot, the carried QC verified by `verify_qc_cached` against the empty cache)
insert their timeouts with the compiled `timeout_insert`. The result is
`CompiledFormTcWitness.pool`, `try_form_tc(3)` forms its TC (`formed_eq`), the TC is
`TcSound` by `formedReach` (no `Pooled` premise), and `TcRouteBound.verifiedTc_formed` gives
the `VStep.verifiedTc` step of `on_verified_tc` on it without a `qcBound` argument.

`gate_not_pooled`: the compiled `on_timeout` gate passes a timeout whose carried QC equals the
lock without running `verify_qc` on it, so `CompiledFormTc.Pooled` does not follow from the
gate. -/
namespace Sumeragi.CompiledTimeoutPoolWitness

open VerifierContractsWitness CompiledFormTcWitness

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier VerifierContracts
open CompiledFormTcProgram (TimeoutVote verifyTimeout verifyTimeoutSignature carriedCheck preimage tryFormTc sigOk)
open CompiledTimeoutPoolProgram
open CompiledTimeoutPool
open CompiledJustify (Tc TcSound)
open CompiledJustify.Example (C4)
open RouteOrigin.Witness (backend)
open CompiledSigningTraceProgram (LockInput)
open CompiledViewInvariant (VState VStep tcSegs tcSig tcView)

/-! ## Three received timeouts -/

/-- The observations of `on_timeout(timeout k)` at receiver 3: height 5, an empty slot, the
lock `None`, `verify_qc_cached(rawQc)` true, the height unchanged after `on_qc`. -/
def received : TimeoutCall := ⟨5, some none, none, true, true⟩

theorem signature_ok {k : Nat} (look : v0.members[k]? = some k) :
    verifyTimeoutSignature v0 verify multi tmo (timeout k) = .ok () := by
  have hv : sigOk verify multi tmo k (timeout k) = true := by
    show verify k (preimage tmo (timeout k)) (timeout k).sig = true
    rw [preimage_timeout]
    exact beq_self_eq_true _
  unfold verifyTimeoutSignature
  simp only [key_timeout look]
  rw [if_neg (by simp [timeout])]
  simp only [carried_ok, hv, if_true]

theorem inserts {k : Nat} (look : v0.members[k]? = some k) :
    onTimeoutInserts v0 verify multi tmo received (timeout k) = true := by
  unfold onTimeoutInserts
  simp only [signature_ok look]
  rfl

theorem sigSeen {k : Nat} (look : v0.members[k]? = some k) : SigSeen vreached treached tmo v0 (timeout k) := by
  intro pk hk
  have := (key_timeout look).symm.trans hk
  cases this
  show vreached k (preimage tmo (timeout k)) (timeout k).sig
  exact ⟨preimage_timeout k, rfl⟩

/-- `verify_qc_cached(rawQc)`: a miss on the empty cache, then the full `verify_qc`. -/
noncomputable def qcCall : CompiledCertCacheProgram.QcCall := ⟨true, 0, 0, true, D.digest (.qc (toQC rawQc)), true, true⟩

theorem qcCall_accepts : (CompiledCertCacheProgram.verifyQcCached qcCall cache).1 = true := by
  simp [CompiledCertCacheProgram.verifyQcCached, qcCall, cache, CompiledCertCacheProgram.reset,
    CompiledCertCacheProgram.hit]

/-- One compiled `on_timeout` insertion of key `k`'s timeout. -/
theorem receivedStep {k : Nat} (look : v0.members[k]? = some k) (p : Pool) :
    PoolStep S T D verify vreached 3 p (timeoutInsert p (timeout k)) :=
  .received p (timeout k) received rfl (inserts look) (sigSeen look) (fun _ _ h => by cases h) cache
    (CompiledCertCache.covered_reset _ _ _) qcCall (fun qc hq => by cases hq; rfl)
    (fun qc hq _ => by cases hq; exact qc_accepted) qcCall_accepts rfl

theorem pool_eq :
    timeoutInsert (timeoutInsert (timeoutInsert (freshPool 4) (timeout 0)) (timeout 1)) (timeout 2) = pool := by
  rfl

/-- **The pool is reached by compiled insertions.** -/
theorem reach : Reach S T D verify vreached 3 pool := by
  rw [← pool_eq]
  exact .step (.step (.step (.fresh 4) (receivedStep (k := 0) rfl _)) (receivedStep (k := 1) rfl _))
    (receivedStep (k := 2) rfl _)

/-- **The formed TC is sound**, by `formedReach`: no `Pooled` premise. -/
theorem formed_sound : TcSound H formedTc :=
  formedReach S T D verify vreached signatureOrigin 3 reach formed_eq formedDen

/-! ## The `on_verified_tc` step without `qcBound` -/

/-- A receiver at view 3 holding no lock. -/
def s₀ : VState := ⟨⟨none, none, none, {}⟩, 3⟩

/-- `on_qc(rawQc, Tc)` from `on_verified_tc(rawFormed, false)`. -/
def tcInput : LockInput := ⟨false, .tc, false, 5, 5, ⟨3, value⟩, none, true⟩

theorem link : TcRouteBound.TcLink rawFormed 3 (some tcInput) :=
  ⟨rfl, fun i hi => by cases hi; exact ⟨rawQc, rfl, rfl⟩⟩

/-- **`VStep.verifiedTc` on the formed TC**, built by `TcRouteBound.verifiedTc_formed` from
the reachable pool: no `qcBound` argument. -/
theorem formed_step :
    VStep s₀ (tcSegs (some tcInput) 3 s₀.view false)
      ⟨tcSig (some tcInput) 3 s₀.view false s₀.sig, tcView 3 s₀.view false⟩ :=
  TcRouteBound.verifiedTc_formed S T D verify vreached 3 s₀ 3 (some tcInput) false reach formed_eq link
    (fun i hi => by cases hi; rfl) (fun i hi => by cases hi; rfl) (fun i hi _ => by cases hi; rfl)
    (by decide)

/-! ## `Pooled` is not implied by the compiled gate -/

/-- `rawQc` with an empty (malformed) bitmap: `verify_qc` rejects it under any backend. -/
def badQc : Qc := { rawQc with signers := [] }

/-- Key 0's timeout of view 3 carrying `badQc`. -/
def badTimeout : TimeoutVote := { timeout 0 with highPqc := some badQc }

/-- `on_timeout(badTimeout)` at receiver 3 while its lock `high_pqc` is `badQc`:
`verify_qc_cached` is not called (its observation is `false`). -/
def badCall : TimeoutCall := ⟨5, some none, some badQc, false, true⟩

theorem badQc_rejected (agg : Aggregate) : verifyQc v0 agg badQc = .error .malformedBitmap := by
  rfl

/-- **The gate does not give `Pooled`.** The compiled `on_timeout` reaches `timeout_insert` on a
timeout whose carried QC equals the lock, without `verify_qc`; `verify_timeout` rejects that
timeout under every backend, and the receiver (key 3) is not its signer, so it satisfies
neither branch of `CompiledFormTc.Pooled`. `PoolStep.received` asks instead for the lock's
soundness (`lockSound`). -/
theorem gate_not_pooled :
    onTimeoutInserts v0 verify multi tmo badCall badTimeout = true ∧
      (∀ agg, verifyTimeout v0 agg verify multi tmo badTimeout ≠ .ok ()) ∧
      ¬ CompiledFormTc.Pooled S T verify vreached 3 badTimeout := by
  have sig : verifyTimeoutSignature v0 verify multi tmo badTimeout = .ok () := by
    have hv : sigOk verify multi tmo 0 badTimeout = true := by
      show verify 0 (preimage tmo badTimeout) (sign 0 [1]) = true
      have : preimage tmo badTimeout = [1] := by
        simp [preimage, tmo, badTimeout, badQc, timeout, CompiledFormTcProgram.hq, rawQc, fx]
      rw [this]
      exact beq_self_eq_true _
    have hk : key v0 badTimeout.instanceId badTimeout.epoch badTimeout.epochContext badTimeout.signer = .ok 0 :=
      (key_ok_iff _ _ _ _ _ _).mpr ⟨rfl, rfl, rfl, rfl⟩
    have hc : carriedCheck badTimeout = .ok () := by
      simp [carriedCheck, badTimeout, badQc, timeout, rawQc, fx, epochEq]
    unfold verifyTimeoutSignature
    simp only [hk]
    rw [if_neg (by simp [badTimeout, timeout])]
    simp only [hc, hv, if_true]
  have rejected : ∀ agg, verifyTimeout v0 agg verify multi tmo badTimeout ≠ .ok () := by
    intro agg
    have err : verifyTimeout v0 agg verify multi tmo badTimeout = .error .highQcInvalid := by
      unfold verifyTimeout
      rw [sig]
      rfl
    rw [err]
    intro h
    cases h
  refine ⟨?_, rejected, ?_⟩
  · unfold onTimeoutInserts
    rw [sig]
    simp [isOk, badCall, badTimeout, timeout, stale, equivocates]
  · rintro ⟨_, ⟨run, _⟩ | ⟨signer, _⟩⟩
    · exact rejected backend run
    · cases signer

end Sumeragi.CompiledTimeoutPoolWitness
