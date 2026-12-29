import FastpqPaymentEvidence
import FastpqProcessContinuity

/-! Tie the transaction cursor, the selected statement and the entire
provider run to one successful call. In particular the caller cannot
choose a second transaction for the ledger witness or a fresh backing
store for each iterator step. -/
namespace Fastpq.Security.PaymentExecution
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open IteratorMapping (Valid load resolver)
open IteratorFlat (Bank)
open MappedSelection (Changes)
open ProcessContinuity (Separate Space Caller mounted Agrees run)
open IteratorAdmission (submission)
open ChargedSelection (context)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1900000
set_option maxRecDepth 16384
noncomputable section

structure Input where
  request : IteratorExecution.Request
  image : Valid request.base
  budget : PaymentChildren.Budget
  ptr : Nat
  tls : FieldDebit.Tls

def decoder (i : Input) := PaymentChildren.decoder i.budget i.ptr i.tls

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (i : Input) (calls : Oracle.Table)

def execute := ChargedSelection.execute v p h raw f (decoder i) i.request calls

theorem projected {result} (ok : execute v p h raw f i calls = some result) :
    IteratorExecution.execute v p h raw f i.request calls = some result :=
  ((ChargedSelection.exact_gate ..).mp ok).2

structure Bound (a : IteratorExecution.Prepared) (t : IteratorAdmission.Prepared)
    (d : Evidence) (state : BundleWork.State) : Prop where
  verified : IteratorExecution.Verified v p h raw f i.request calls a t d state
  payment : PaymentEvidence.Bound i.budget i.ptr i.tls (context a t) i.request.signedBytes d
  ordinal : d.ordinal.toNat = i.request.position
  provider : a.env.provider = i.request.base
  slide : a.input.slide = i.request.slide
  available : ∃ sp ptr, Space a.input t i.request.base sp ptr
  process : Separate a.input t i.request.base →
    ∀ rest prior m, Changes i.request.base (load rest prior i.request.base) m →
    ∀ sp ptr, Space a.input t i.request.base sp ptr →
    ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
    ∀ caller : Caller,
      let proc := mounted m i.request.base sp ptr a.input t fill
      a.env.resolver = resolver proc i.request.base ∧ Agrees a.input t proc ∧
        run v raw f i.request.base sp ptr a.input t
          (IteratorBatch.contextAt p h a.input a.env calls t.wire)
          state caller t.wire.frames.length 0 proc regs BundleWork.initial

theorem authorized {d state} (ok : execute v p h raw f i calls = some (d,state)) :
    ∃ a t, Bound v p h raw f i calls a t d state := by
  obtain ⟨get,pass⟩ := (ChargedSelection.exact_gate ..).mp ok
  obtain ⟨a,t,proof,provider,slide,space,process⟩ :=
    ProcessContinuity.executed v raw f p h i.request calls i.image pass
  have selected := ChargedSelection.selected v p h raw f (decoder i) i.request calls get proof
  exact ⟨a,t,proof,PaymentEvidence.bound selected,proof.batch.bound.ordinal.trans proof.position,
    provider,slide,space,process⟩

theorem witness {d state cols} (sheet : ConcreteAir.Sheet)
    (ok : execute v p h raw f i calls = some (d,state))
    (rows : LedgerRows.Witness v h.code sheet i.request.candidate.source.fixed.statement cols) :
    ∃ a t, Bound v p h raw f i calls a t d state ∧
      BlockReader.Corresponds (context a t).origin (context a t).text i.request.signedBytes d
        (context a t).request v h.code sheet (submission a.input t).source cols := by
  obtain ⟨a,t,proof⟩ := authorized v p h raw f i calls ok
  have gate := ChargedSelection.selected v p h raw f (decoder i) i.request calls
    ((ChargedSelection.exact_gate ..).mp ok).1 proof.verified
  rw [← proof.verified.candidate] at rows
  exact ⟨a,t,proof,(ChargedPayment.witness (prog := h.code) (sheet := sheet)
    (v := v) (cols := cols) gate rows).2⟩

end
end Fastpq.Security.PaymentExecution
