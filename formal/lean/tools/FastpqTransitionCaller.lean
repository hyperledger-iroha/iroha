import FastpqBundlePC
import FastpqPaymentExecution

/-! The bytes consumed at the linked effect wrapper are the indexed
bytes of the original compact proof. Its success result and receipt
belong to the same charged invocation. -/
namespace Fastpq.Security.TransitionCaller
open FieldRealization (Base Extension)
open IteratorAdmission (memory submission)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 900000
set_option maxRecDepth 16384
noncomputable section

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (i : PaymentExecution.Input) (calls : Oracle.Table)
  (d : Evidence) (state : BundleWork.State)

def Called :=
  ∃ a t, PaymentExecution.Bound v p h raw f i calls a t d state ∧
    ∃ bs receipt, t.wire.frames[i.request.position]? = some bs ∧
      BundleVerify.enter .effect a.input.slide t.args (memory a.input t.wire) =
        some (bs,a.input.limits) ∧
      BundlePC.accepts v p h {(submission a.input t) with bytes := bs} calls
        a.input.limits raw f .effect a.input.slide = true ∧
      Implementation.decision v p h
        (BundleAdmission.submission (submission a.input t) bs a.input.limits) calls =
        some receipt ∧ state.roots[i.request.position]? = some receipt.1

theorem called {a t} (pass : PaymentExecution.Bound v p h raw f i calls a t d state) :
    Called v p h raw f i calls d state := by
  obtain ⟨bs,receipt,frame,ok,root⟩ := pass.verified.batch.root
  obtain ⟨actual,read,entered⟩ := pass.verified.batch.bound.proof
  have eq := Option.some.inj (read.symm.trans frame)
  rw [eq] at entered
  rw [pass.verified.position] at frame root
  refine ⟨a,t,pass,bs,receipt,frame,entered,?_,ok,root⟩
  rw [BundlePC.decision v p h _ calls _ raw f .effect a.input.slide a.input.mapped]
  unfold BundleAdmission.submission at ok
  rw [ok];rfl

end
end Fastpq.Security.TransitionCaller
