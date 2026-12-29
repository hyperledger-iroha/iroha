import FastpqChargedPayment
import FastpqMappedSelection

/-! Feed the charged field walk into the selected bundle payment. The
signature, decoded transfer, ledger step, statement and machine calls
share one request. The projection theorem identifies exactly which
extra input condition the field walk imposes on provider admission. -/
namespace Fastpq.Security.ChargedSelection
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open IteratorExecution (Request Prepared prepare close)
open IteratorAdmission (memory submission)
open IteratorMapping (load)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1900000
set_option maxRecDepth 16384
noncomputable section

def context (a : Prepared) (t : IteratorAdmission.Prepared) :=
  ManifestEvidence.install (BundleSelection.canonical (IteratorAdmission.context a.input t))

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ) (r : ChargedPayment.Decoder)
  (q : Request) (calls : Oracle.Table)

def batch (a : Prepared) : Option (Evidence × BundleWork.State) := do
  let t ← IteratorAdmission.prepare a.input
  let d ← ChargedPayment.admit r (context a t) a.input.signedBytes (submission a.input t).source
  let state ← IteratorLoop.linkedRun v raw f .effect a.input.slide
    (IteratorBatch.contextAt p h a.input a.env calls t.wire)
    a.env.provider a.env.resolver (memory a.input t.wire) a.input.layout.outer
  return (d,state)

def execute : Option (Evidence × BundleWork.State) := do
  let a ← prepare q
  let result ← batch v p h raw f r calls a
  let _ ← close a
  return result

def Readable (bs : Bytes) := ∃ e, ChargedPayment.envelope r bs = some e

theorem batch_iff {a result} :
    batch v p h raw f r calls a = some result ↔ Readable r a.input.signedBytes ∧
      IteratorBatch.execute v p h raw f a.input a.env calls = some result := by
  constructor
  · intro ok
    obtain ⟨t,prep,more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨d,admitted,done⟩ := Option.bind_eq_some_iff.mp more
    obtain ⟨get,pass⟩ := ChargedPayment.exact_gate.mp admitted
    exact ⟨get,Option.bind_eq_some_iff.mpr ⟨t,prep,Option.bind_eq_some_iff.mpr ⟨d,pass,done⟩⟩⟩
  · rintro ⟨get,ok⟩
    obtain ⟨t,prep,more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨d,admitted,done⟩ := Option.bind_eq_some_iff.mp more
    exact Option.bind_eq_some_iff.mpr ⟨t,prep,Option.bind_eq_some_iff.mpr
      ⟨d,ChargedPayment.exact_gate.mpr ⟨get,admitted⟩,done⟩⟩

theorem exact_gate {result} : execute v p h raw f r q calls = some result ↔
    Readable r q.signedBytes ∧ IteratorExecution.execute v p h raw f q calls = some result := by
  have eq : ∀ a, prepare q = some a → a.input.signedBytes = q.signedBytes := by
    intro a ok
    obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp ok
    rfl
  constructor
  · intro ok
    obtain ⟨a,prep,more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨pair,step,done⟩ := Option.bind_eq_some_iff.mp more
    obtain ⟨get,pass⟩ := (batch_iff v p h raw f r calls).mp step
    rw [eq a prep] at get
    exact ⟨get,Option.bind_eq_some_iff.mpr ⟨a,prep,Option.bind_eq_some_iff.mpr ⟨pair,pass,done⟩⟩⟩
  · rintro ⟨get,ok⟩
    obtain ⟨a,prep,more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨pair,step,done⟩ := Option.bind_eq_some_iff.mp more
    rw [← eq a prep] at get
    exact Option.bind_eq_some_iff.mpr ⟨a,prep,Option.bind_eq_some_iff.mpr
      ⟨pair,(batch_iff v p h raw f r calls).mpr ⟨get,step⟩,done⟩⟩

theorem selected {a t d state}
    (get : Readable r q.signedBytes)
    (proof : IteratorExecution.Verified v p h raw f q calls a t d state) :
    ChargedPayment.admit r (context a t) q.signedBytes (submission a.input t).source = some d := by
  have gate := proof.batch.admitted
  unfold IteratorBatch.payment at gate
  have pass := ((BundleAdmission.exact_gate _ _ _ _ _ _ _ _ _ _ _ _ _ a.input.mapped d).mp gate).1
  rw [proof.signedBytes] at pass
  exact ChargedPayment.exact_gate.mpr ⟨get,by rw [StrictSource.admit_eq];exact pass⟩

/-- The witness is for the original candidate, before the iterator
installs its effect caller. Its fixed statement is preserved. -/
theorem witness {d state cols} (sheet : ConcreteAir.Sheet)
    (image : IteratorMapping.Valid q.base)
    (ok : execute v p h raw f r q calls = some (d,state))
    (rows : LedgerRows.Witness v h.code sheet q.candidate.source.fixed.statement cols) :
    ∃ a t, IteratorExecution.Verified v p h raw f q calls a t d state ∧
      ChargedPayment.Authenticated r (context a t) q.signedBytes d ∧
      d.ordinal.toNat = q.position ∧
      BlockReader.Corresponds (context a t).origin (context a t).text q.signedBytes d
        (context a t).request v h.code sheet (submission a.input t).source cols ∧
      ∀ rest prior m, MappedSelection.Changes q.base (load rest prior q.base) m →
        a.env.resolver = IteratorMapping.resolver m q.base ∧
        MappedSelection.EveryFrame v raw f m q.base a.input t
          (IteratorBatch.contextAt p h a.input a.env calls t.wire) state := by
  obtain ⟨get,pass⟩ := (exact_gate v p h raw f r q calls).mp ok
  obtain ⟨a,t,proof,_,_,all⟩ := MappedSelection.executed v raw f p h q calls image pass
  have accepted := selected v p h raw f r q calls get proof
  rw [← proof.candidate] at rows
  obtain ⟨auth,bound⟩ := ChargedPayment.witness (prog := h.code) (sheet := sheet)
    (v := v) (cols := cols) accepted rows
  refine ⟨a,t,proof,auth,proof.batch.bound.ordinal.trans proof.position,bound,?_⟩
  intro rest prior m keep
  obtain ⟨same,_,_,frames⟩ := all rest prior m keep
  exact ⟨same,frames⟩

end
end Fastpq.Security.ChargedSelection
