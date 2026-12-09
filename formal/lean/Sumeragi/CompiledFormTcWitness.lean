import Sumeragi.VerifierContractsWitness
import Sumeragi.CompiledFormTc

/-! # A locally formed TC on the witness history

The instance of `CompiledFormTc.formed` on `VerifierContractsWitness`'s four validators:
keys 0, 1 and 2 each pooled a timeout of view 3 at height 5 that carries the Prepare
aggregate `rawQc`, each passed the compiled `verify_timeout` under a backend that accepts
every valid single signature, the compiled `try_form_tc(3)` forms a TC from the pool, and
that TC is `TcSound`. Every premise of `Pooled` and `SignatureOrigin` is proved here, so
the hypotheses of `formed` hold together on a history whose verifier accepts something. -/
namespace Sumeragi.CompiledFormTcWitness

open VerifierContractsWitness

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier VerifierContracts
open CompiledFormTcProgram (TimeoutVote Verify verifyTimeout verifyTimeoutSignature carriedCheck preimage tryFormTc sigOk)
open CompiledFormTc (Pooled SeenTimeout SignatureOrigin)
open CompiledJustify (Tc TcSound)
open CompiledJustify.Example (C4)
open RouteOrigin.Witness (backend)

/-- Each key's canonical single signature over timeout bytes. -/
def sign (pk : Nat) (bytes : List UInt8) : Nat := pk * 256 + bytes.foldl (fun a b => a + b.toNat) 0

/-- `Crypto::verify`: accepts every valid single signature. -/
def verify : Verify := fun pk bytes sig => sig == sign pk bytes

/-- Key `k`'s timeout of view 3 at height 5, carrying `rawQc`. -/
def timeout (k : Nat) : TimeoutVote := ⟨hash0, 0, hash0, 5, 3, some rawQc, k, sign k [1], none⟩

/-- The timeout pool of view 3, one slot per member: keys 0, 1 and 2, key 3's slot empty. -/
def pool : List (Option TimeoutVote) := [some (timeout 0), some (timeout 1), some (timeout 2), none]

/-- `Crypto::aggregate`: the sum of the signatures. -/
def aggregate : List Nat → Option Nat := fun sigs => some (sigs.foldl (· + ·) 0)

/-- The single-signature verifications the receiver ran. -/
def vreached : Nat → List UInt8 → Nat → Prop := fun pk bytes sig => bytes = [1] ∧ sig = sign pk [1]

theorem signatureOrigin : SignatureOrigin C4 v0 5 tmo verify vreached tlog := by
  intro pk a sig seen _ _ _ _ _ _ _
  obtain ⟨bytes, _⟩ := seen
  by_cases hit : (a.view, a.hq) = ((3 : UInt64), some (3 : UInt64))
  · simp only [Prod.mk.injEq] at hit
    obtain ⟨hv, hh⟩ := hit
    exact ⟨0, by simp [tlog, hv, hh]⟩
  · simp [tmo, hit] at bytes

theorem carried_ok (k : Nat) : carriedCheck (timeout k) = .ok () := by
  simp [carriedCheck, timeout, rawQc, fx, epochEq]

theorem preimage_timeout (k : Nat) : preimage tmo (timeout k) = [1] := by
  simp [preimage, tmo, timeout, CompiledFormTcProgram.hq, rawQc, fx]

theorem key_timeout {k : Nat} (look : v0.members[k]? = some k) :
    key v0 (timeout k).instanceId (timeout k).epoch (timeout k).epochContext (timeout k).signer = .ok k :=
  (key_ok_iff _ _ _ _ _ _).mpr ⟨rfl, rfl, rfl, look⟩

theorem timeout_ok {k : Nat} (look : v0.members[k]? = some k) :
    verifyTimeout v0 backend verify multi tmo (timeout k) = .ok () := by
  have hv : sigOk verify multi tmo k (timeout k) = true := by
    show verify k (preimage tmo (timeout k)) (timeout k).sig = true
    rw [preimage_timeout]
    exact beq_self_eq_true _
  have hsig : verifyTimeoutSignature v0 verify multi tmo (timeout k) = .ok () := by
    unfold verifyTimeoutSignature
    simp only [key_timeout look]
    rw [if_neg (by simp [timeout])]
    simp only [carried_ok, hv, if_true]
  unfold verifyTimeout
  rw [hsig]
  dsimp only [timeout]
  rw [qc_ok]

theorem pooled_timeout {k : Nat} (look : v0.members[k]? = some k) :
    Pooled S T verify vreached 0 (timeout k) := by
  refine ⟨rfl, .inl ⟨timeout_ok look, fun pk hk => ?_, fun qc hq => ?_⟩⟩
  · have := (key_timeout look).symm.trans hk
    cases this
    show vreached k (preimage tmo (timeout k)) (timeout k).sig
    exact ⟨preimage_timeout k, rfl⟩
  · cases hq
    exact seen_rawQc

theorem pooled : ∀ t, some t ∈ pool → Pooled S T verify vreached 0 t := by
  intro t mem
  simp only [pool, List.mem_cons, List.mem_nil_iff, or_false, Option.some.injEq, reduceCtorEq] at mem
  rcases mem with rfl | rfl | rfl
  · exact pooled_timeout rfl
  · exact pooled_timeout rfl
  · exact pooled_timeout rfl

/-- The TC `try_form_tc(3)` forms. -/
def rawFormed : CompiledTcVerifierProgram.TimeoutCert :=
  ⟨hash0, 0, hash0, 5, 3, entries, sign 0 [1] + sign 1 [1] + sign 2 [1], some rawQc⟩

def ts : List TimeoutVote := [timeout 0, timeout 1, timeout 2]

theorem sameView_pool : CompiledFormTcProgram.sameView pool 3 = ts := by
  rfl

theorem high_sorted : ts.mergeSort CompiledFormTcProgram.highFirst = ts :=
  List.mergeSort_of_pairwise (by decide)

theorem signer_sorted : (ts.take (committeeQ 4)).mergeSort (fun a b => decide (a.signer ≤ b.signer)) = ts :=
  List.mergeSort_of_pairwise (by decide)

theorem formed_eq : tryFormTc C4.members aggregate none pool 3 = some rawFormed := by
  unfold tryFormTc
  rw [sameView_pool]
  show CompiledFormTcProgram.formTc 4 aggregate ts = some rawFormed
  unfold CompiledFormTcProgram.formTc
  simp only [high_sorted, signer_sorted]
  rfl

/-- The abstract TC the formed certificate denotes. -/
noncomputable def formedTc : Tc := denote C4.members rawFormed true

theorem formedDen : Denotes C4.members rawFormed formedTc := denote_denotes C4.unique (by decide) true

/-- **The formed TC is sound**: `CompiledFormTc.formed` with every hypothesis discharged. -/
theorem formed_sound : TcSound H formedTc :=
  CompiledFormTc.formed S T verify vreached signatureOrigin 0 pool pooled formed_eq formedDen

end Sumeragi.CompiledFormTcWitness
