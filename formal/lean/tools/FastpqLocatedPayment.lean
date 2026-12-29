import FastpqIteratorFixups
import FastpqProcessPlacement
import FastpqPaymentExecution

/-! Construct one placement for the linked provider, the mutable iterator,
the stack and the reserved payment inputs. Rerun the charged selection at
that address with the same evidence and state. Keep one transaction context
and one admitted statement for all satisfying witness columns.

The checked image and external imports are supplied by the loader model.
The search constructs addresses in that model. TODO: establish that the
host honors these reservations and realizes the caller convention. -/
namespace Fastpq.Security.LocatedPayment
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open AuthenticatedExecution (Evidence)
open IteratorMapping (Valid Process resolver)
open IteratorFixups (File Imports Installed)
open IteratorFlat (Bank)
open IteratorAdmission (submission)
open IteratorExecution (Request Prepared)
open ChargedSelection (context)
open ProcessPlacement (Geometry Placed base pick scratch relocate)
open ProcessContinuity (Space Caller mounted Agrees run)
set_option maxHeartbeats 1900000
set_option maxRecDepth 16384
noncomputable section

/-- Only the provider address and its bound proofs depend on the placement.
The original cursor, thread-local state and decode budget pass through. -/
def atBase (q : Request) (budget : PaymentChildren.Budget) (ptr : Nat) (tls : FieldDebit.Tls)
    {b : Nat} (valid : Valid b) : PaymentExecution.Input :=
  ⟨relocate q valid,valid,budget,ptr,tls⟩

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
  (f : VerifierReport.Event → σ)
  (q : Request) (budget : PaymentChildren.Budget) (ptr : Nat) (tls : FieldDebit.Tls)
  (calls : Oracle.Table) {d : Evidence} {state : BundleWork.State}
  {a moved : Prepared} {t : IteratorAdmission.Prepared} {b : Nat}

/-- Both preparation stages are functions. Their results cannot vary with
the choice of witness or with the proof used to recover them. -/
private theorem unique
    (one : IteratorExecution.Verified v p h raw f q calls a t d state)
    {a' t'} (two : IteratorExecution.Verified v p h raw f q calls a' t' d state) :
    a' = a ∧ t' = t := by
  have eq := Option.some.inj (two.prepared.symm.trans one.prepared)
  subst a'
  exact ⟨rfl,Option.some.inj (two.batch.prepared.symm.trans one.batch.prepared)⟩

def EveryWitness (q : Request) (a : Prepared) (t : IteratorAdmission.Prepared) (d : Evidence) :=
  ∀ sheet cols, LedgerRows.Witness v h.code sheet q.candidate.source.fixed.statement cols →
    BlockReader.Corresponds (context a t).origin (context a t).text q.signedBytes d
      (context a t).request v h.code sheet (submission a.input t).source cols

theorem fixed (i : PaymentExecution.Input)
    (ok : PaymentExecution.execute v p h raw f i calls = some (d,state))
    (verified : IteratorExecution.Verified v p h raw f i.request calls a t d state) :
    PaymentEvidence.Bound i.budget i.ptr i.tls (context a t) i.request.signedBytes d ∧
      d.ordinal.toNat = i.request.position ∧ EveryWitness v h i.request a t d := by
  obtain ⟨other,seen,proof⟩ := PaymentExecution.authorized v p h raw f i calls ok
  obtain ⟨same,eq⟩ := unique v p h raw f i.request calls verified proof.verified
  subst other seen
  refine ⟨proof.payment,proof.ordinal,?_⟩
  intro sheet cols rows
  obtain ⟨other,seen,bound,corresponds⟩ := PaymentExecution.witness v p h raw f i calls sheet ok rows
  obtain ⟨same,eq⟩ := unique v p h raw f i.request calls verified bound.verified
  subst other seen
  exact corresponds

variable (file : File) (prior : Process) (links : Imports)

/-- Physical execution for the constructed stack and cursor. All callers
that preserve the saved register width use the same image and data. -/
def Mutable (a : Prepared) (t : IteratorAdmission.Prepared) (state : BundleWork.State)
    (b : Nat) (m : Process) (fill regs : Bank) (caller : Caller) : Prop :=
  let sp := scratch a.input t b
  let proc := mounted m b sp (sp+112) a.input t fill
  a.env.resolver = resolver proc b ∧ Agrees a.input t proc ∧
    run v raw f b sp (sp+112) a.input t (IteratorBatch.contextAt p h a.input a.env calls t.wire)
      state caller t.wire.frames.length 0 proc regs BundleWork.initial

structure Located (original a : Prepared) (t : IteratorAdmission.Prepared)
    (d : Evidence) (state : BundleWork.State) (b : Nat) (m : Process) : Prop where
  place : Placed original.input t b
  rerun : PaymentExecution.execute v p h raw f (atBase q budget ptr tls place.image) calls =
    some (d,state)
  verified : IteratorExecution.Verified v p h raw f (relocate q place.image) calls a t d state
  input : a.input = original.input
  owners : a.owners = original.owners
  wire : a.wire = original.wire
  provider : a.env.provider = b
  slide : a.input.slide = q.slide
  payment : PaymentEvidence.Bound budget ptr tls (context a t) q.signedBytes d
  ordinal : d.ordinal.toNat = q.position
  witnesses : EveryWitness v h q a t d
  loader : Installed file prior b links m
  localSlot : Placed a.input t (scratch a.input t b)
  space : Space a.input t b (scratch a.input t b) (scratch a.input t b+112)
  direct : Mutable v p h raw f calls a t state b m (fun _ => 0) (fun _ => 0) ProcessContinuity.direct
  each : ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 →
    ∀ caller, Mutable v p h raw f calls a t state b m fill regs caller

/-- The checked fixups supply the updated map. The reserved capacities
supply the separation proof. Neither is an independent input to the run. -/
theorem locate
    (read : ChargedSelection.Readable (PaymentChildren.decoder budget ptr tls) q.signedBytes)
    (checked : IteratorFixups.accepts file = true)
    (real : ProcessPlacement.Realized v p h raw f q calls a t d state b) :
    ∃ moved m, Located v p h raw f q budget ptr tls calls file prior links a moved t d state b m := by
  obtain ⟨place,moved,pass,verified,input,owners,wire,provider,slide,slot,space,all⟩ := real
  let i := atBase q budget ptr tls place.image
  have rerun : PaymentExecution.execute v p h raw f i calls = some (d,state) :=
    (ChargedSelection.exact_gate v p h raw f (PaymentExecution.decoder i) i.request calls).mpr
      ⟨read,pass⟩
  obtain ⟨bound,ordinal,witnesses⟩ := fixed v p h raw f calls i rerun verified
  obtain ⟨m,loaded⟩ := IteratorFixups.initialized checked place.image prior links
  have runner := all (IteratorFixups.raw file) prior m loaded.changes _ _ space
  exact ⟨moved,m,place,rerun,verified,input,owners,wire,provider,slide,bound,ordinal,witnesses,
    loaded,slot,space,runner _ _ (fun _ => by decide) (by decide) ProcessContinuity.direct,runner⟩

/-- In at most 131 probes, from any successful charged selection, even
when its original provider location did not reserve four full pages. -/
theorem charged
    (ok : ChargedSelection.execute v p h raw f (PaymentChildren.decoder budget ptr tls)
      q calls = some (d,state))
    (checked : IteratorFixups.accepts file = true) :
    ∃ a t, IteratorExecution.Verified v p h raw f q calls a t d state ∧ Geometry a.input t ∧
      pick a.input t 0 ≤ 130 ∧ ∃ moved m,
        Located v p h raw f q budget ptr tls calls file prior links a moved t d state
          (base (pick a.input t 0)) m := by
  obtain ⟨read,pass⟩ := (ChargedSelection.exact_gate ..).mp ok
  obtain ⟨a,t,verified,shape,_,search⟩ := ProcessPlacement.executed v p h raw f q calls pass
  obtain ⟨_,bound,real⟩ := search 0 (by decide)
  exact ⟨a,t,verified,shape,bound,
    locate v p h raw f q budget ptr tls calls file prior links read checked real⟩

theorem executed (i : PaymentExecution.Input)
    (ok : PaymentExecution.execute v p h raw f i calls = some (d,state))
    (checked : IteratorFixups.accepts file = true) :
    ∃ a t, IteratorExecution.Verified v p h raw f i.request calls a t d state ∧ Geometry a.input t ∧
      pick a.input t 0 ≤ 130 ∧ ∃ moved m,
        Located v p h raw f i.request i.budget i.ptr i.tls calls file prior links a moved t d state
          (base (pick a.input t 0)) m :=
  charged v p h raw f i.request i.budget i.ptr i.tls calls file prior links ok checked

end
end Fastpq.Security.LocatedPayment
