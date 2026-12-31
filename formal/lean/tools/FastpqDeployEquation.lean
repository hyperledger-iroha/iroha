import FastpqSignatureExit

/-! At the fixed-array entry the caller has already rejected the identity
encoding of R. Derive the returned word directly from the borrowed frame
and the mapped group computation, without running the slice adapter. -/
namespace Fastpq.Security.DeployEquation
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point decodePoint verifyEd challenge opposite order compress expected)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000

variable {m : Process} {slide : Nat}

private theorem arguments (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a : Caller} {s : Stack} {sig key : Bytes} {msg : Hash} {p : Point}
    (inputs : ChallengeInputs.Borrow a s sig key msg.toList)
    (coords : SignatureExit.coordinates a s = p) (ok : decodePoint key = some p)
    (len : sig.length = 64) :
    SignatureExit.frameArgs m slide a s =
      some (challenge key msg (sig.take 32),opposite p,little (sig.drop 32)) := by
  have native := ImportLink.context h.1
  have image := ChallengeLink.affine (ContextLink.challenge native)
  obtain ⟨block,t,called,receipt⟩ := ChallengeInputs.borrowed native v inputs
  simp only [SignatureExit.frameArgs,inputs.signature,called,bind,Option.bind_some,coords,
    ChallengeStack.recovered,AffineMachine.arguments image v _ _ _ len _ ok,receipt.digest,
    challenge,SignatureInput.transcript]

/-- Both exits restore the saved registers and the caller's return address.
A noncanonical scalar returns 5 before the group operation. On the other
path the low byte is 255 precisely when the compressed point matches R. -/
theorem agreement (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) {sig key : Bytes} {msg : Hash} {p : Point}
    (inputs : ChallengeInputs.Borrow a s sig key msg.toList)
    (coords : SignatureExit.coordinates a s = p) (ok : decodePoint key = some p)
    (len : sig.length = 64) (nonid : sig.take 32 ≠ writeLE 32 1)
    (depth : 2560 ≤ a.sp) (safe : ReturnFrame.SignatureSafe a) :
    ∃ w : Nat, ReturnMachine.execute m slide a s t lr (ReturnFrame.readBack a s t lr)
        (fun _ => SignatureExit.compute m slide a s) = some (ReturnFrame.returnTo a w) ∧
      (w = 5 ∨ w = 0xffffffff) ∧ (w % 256 = 255 ↔ verifyEd key msg sig = true) := by
  rw [ReturnMachine.readBack inputs depth safe]
  have width : (sig.drop 32).length = 32 := by simp [len]
  by_cases valid : little (sig.drop 32) < order
  · obtain ⟨q,point,eq⟩ := GroupEquation.decision h v ok
      (challenge key msg (sig.take 32)) _ (Nat.mod_lt _ (by decide)) valid
      (fun _ => 0) SignatureExit.scratch
    have result : SignatureExit.compute m slide a s = some q := by
      rw [SignatureExit.compute,arguments h v inputs coords ok len,Option.bind_some]
      exact point
    refine ⟨ReturnMachine.value sig q,ReturnMachine.decision h v a s t lr depth sig len
      (compute := fun _ => SignatureExit.compute m slide a s) result,?_⟩
    change compress q = expected key msg (sig.take 32) (little (sig.drop 32)) p at eq
    simp only [ReturnMachine.value,valid,↓reduceIte,ReturnMachine.exitValue,eq,verifyEd,
      ok,Option.any_some,len,decide_eq_true nonid,SignatureInput.scalarBytes_eq _ width,
      decide_true,Bool.true_and]
    split <;> rename_i cmp <;> simp [cmp]
  · refine ⟨5,ReturnMachine.refused h v a s t lr sig len valid _,Or.inl rfl,?_⟩
    simp [verifyEd,ok,SignatureInput.scalarBytes_eq _ width,valid]

#print axioms agreement
end Fastpq.Security.DeployEquation
