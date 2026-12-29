import PlanBounds
import FastpqDispatchLookup

/-! The ordinary transfer uses the same transaction, selector path
and output slot after a cache hit or a successful cold lookup. The
publication proof is conditional on the lookup and frame contract.

TODO: derive those conditions from the loaded program, including the
cold serializer, successful return and the ordering of memory accesses. -/
namespace Fastpq.Security.PlanPublication
open DispatchCopy (Bytes word)
open DispatchGuards (Trace)
open DispatchJournal (journal)
open DispatchOrigin (Context)
open DispatchOriginLayout (unpack read write)
open DispatchProvenance (Returned Run)
open DispatchHandoff (Words)
open DispatchScope (State)
open PlanBounds (Input CoreInput Captured Executed execute)
open AuthenticatedExecution (Evidence)
open StatementVerifier (Program)
open ConcreteAir (Sheet)
open Verified (profile)
set_option maxHeartbeats 800000
set_option maxRecDepth 16384

/-- Each pair of completed lookups must supply the authenticated
digest to the very selector that returned the metered origin. -/
def Bound (i : Input) (d : Evidence) : Prop :=
  ∀ {σ : Type} (s : State σ) (c : Context) init ctor, DispatchConstructor.Layout ctor →
    ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
    r 3 = ctor.reg 8 →
    DispatchGuardFrame.Protected ctor (r 1) →
    DispatchFlags.Fields ctor.mem (r 1) s c →
    DispatchDigest.Protected ctor (r 1) → DispatchDigest.Fields ctor.mem (r 1) c →
    DispatchSlot.Layout ctor.mem (ctor.reg 0) (r 4) 1 →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+6452) →
    DispatchProvenance.Apart (r 1) (journal ctor.mem (r 1)) (l+608+9360) →
    ∀ (a stack scratch : Words) (privateStack lifeStack : Bytes) (spill stale : Nat)
      (noise : Nat → Words) (caller slots : Words) (z profile : Bool),
      let m := (DispatchConstructor.returned init ctor).mem
      journal m (r 1) = journal ctor.mem (r 1) ∧
      ∃ out o x,
        let result := write m (l+608+6452) out
        let arg := write result (l+608+9360) out
        Trace d l (ctor.reg 0) r a stack scratch m privateStack spill stale out x ∧
        (∀ _frame : DispatchCache.Layout (ctor.reg 0) (l+176),
          DispatchLookup.Cases d.tx.payloadBytes (ctor.reg 0) (l+176)) ∧
        DispatchCache.Selected d l (ctor.reg 0) r a stack m privateStack stale out ∧
        Returned d s c l (r 1) (ctor.reg 0) (r 4) m privateStack spill stale out o ∧
        DispatchMeter.Metered d r (l+608) a stack (word m) scratch result x ∧
        DispatchOrigin.Delivered i.request.signedBytes d r (l+608) a stack (word m) scratch result x (ctor.reg 0) ∧
        unpack (x.slot 9360) (x.slot 9368) = out ∧ read arg (x.reg 1) = out ∧
        Run i.request.signedBytes d i.initial i.record.finalWorld s r l t u x arg lifeStack out o scratch noise caller slots z profile

theorem bound {h : Program} {i : Input} {d : Evidence} (ran : Executed h i d) : Bound i d := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,guards,_⟩ := ran
  obtain ⟨_,_,_,_,source,_,_,go⟩ := guards
  intro σ s c init ctor ok r l t u frame input fee protect flags intact view layout first second
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  obtain ⟨addr,out,o,x,trace,rest⟩ := go s c init ctor ok r l t u frame input fee protect flags
    intact view layout first second a stack scratch privateStack lifeStack spill stale noise
    caller slots z profile
  exact ⟨addr,out,o,x,trace,DispatchLookup.available d.tx.payloadBytes,
    DispatchCache.selected trace source,rest⟩

/-- Specialize the publication result to the payment whose execution
and two ledger updates are identified by the original witness. -/
theorem captured_witness (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet)
    {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
    {i : CoreInput} {calls d s cols}
    (ok : execute p h f raw i.source.archive.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Captured p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (PlanBounds.project i.source.archive.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (PlanBounds.project i.source.archive.tape.payment) calls d s cols ∧
      Bound i.source.archive.tape.payment d := by
  obtain ⟨captured,auth,corr⟩ := PlanBounds.captured_witness p h sheet f raw (i := i) ok air
  exact ⟨captured,auth,corr,bound captured.1.1.1.2.2.2⟩

#print axioms bound
#print axioms captured_witness

end Fastpq.Security.PlanPublication
