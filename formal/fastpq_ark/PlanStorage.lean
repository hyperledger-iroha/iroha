import PlanBounds
import FastpqDispatchGuardFrame

/-! Start the journal projection before construction of the fee object.
Only the world pointer, the journal discriminant and the origin field
must be disjoint from the constructor's writes. The callback still owns
its effects and may change the world pointer or remove the journal.

TODO: derive the initial borrowed objects, their layout and frame
separation from the loader, allocator and preceding Rust execution. -/
namespace Fastpq.Security.PlanStorage
open DispatchConstructor (Cpu Layout returned)
open DispatchCopy (Bytes word)
open DispatchGuardFrame (Disjoint unchanged)
open DispatchJournal (Valid Represents journal)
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

/-- All storage assumptions refer to the constructor input. The conclusion
uses the bytes of its output through the selector and both setup loads. -/
def Before (i : Input) (d : Evidence) : Prop :=
  ∀ {σ : Type} (s : State σ) (c : DispatchOrigin.Context) (init : Nat → Words) (ctor : Cpu),
    Layout ctor → ∀ r l t u, DispatchLifecycle.Layout r l t u → DispatchMeter.Input d r →
    r 3 = ctor.reg 8 →
    let j := journal ctor.mem (r 1)
    Valid ctor.mem (r 1) → Represents ctor.mem j s → Disjoint ctor (r 1) →
    DispatchProvenance.Apart (r 1) j (l+608+6452) → DispatchProvenance.Apart (r 1) j (l+608+9360) →
    ∀ (a stack scratch : Words) (privateStack lifeStack : Bytes) (spill stale : Nat)
      (noise : Nat → Words) (caller slots : Words) (z profile : Bool),
      let m := (returned init ctor).mem
      journal m (r 1) = j ∧ read m (j+336) = read ctor.mem (j+336) ∧
      ∃ out o x,
        let result := write m (l+608+6452) out
        let arg := write result (l+608+9360) out
        Returned d s c l (r 1) (ctor.reg 0) (r 4) m privateStack spill stale out o ∧
        DispatchMeter.Metered d r (l+608) a stack (word m) scratch result x ∧
        DispatchOrigin.Delivered i.request.signedBytes d r (l+608) a stack (word m)
          scratch result x (ctor.reg 0) ∧
        unpack (x.slot 9360) (x.slot 9368) = out ∧ read arg (x.reg 1) = out ∧
        Run i.request.signedBytes d i.initial i.record.finalWorld s r l t u x arg lifeStack
          out o scratch noise caller slots z profile

theorem before {h : Program} {i : Input} {d : Evidence} (ran : Executed h i d) : Before i d := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,selected,_⟩ := ran
  obtain ⟨_,_,_,_,run⟩ := selected
  intro σ s c init ctor ok r l t u frame input fee j valid rep apart first second
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile
  obtain ⟨addr,v,model,body⟩ := unchanged s init ctor (r 1) ok valid rep apart
  rw [addr] at body
  refine ⟨addr,body,?_⟩
  exact run s c init ctor ok r l t u frame input fee v model
    (by rw [addr]; exact first) (by rw [addr]; exact second)
    a stack scratch privateStack lifeStack spill stale noise caller slots z profile

/-- The represented journal before construction suffices for the native
origin projection of the very payment that produced the AIR statement. -/
theorem captured_witness (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet)
    {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
    {i : CoreInput} {calls d s cols}
    (ok : execute p h f raw i.source.archive.tape.payment calls = some (d,s))
    (air : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Captured p h f raw i calls d s ∧
      BudgetPayment.Authorized p h f raw (PlanBounds.project i.source.archive.tape.payment) calls d s ∧
      BudgetPayment.Corresponds p h sheet f raw (PlanBounds.project i.source.archive.tape.payment) calls d s cols ∧
      Before i.source.archive.tape.payment d := by
  obtain ⟨captured,auth,corr⟩ := PlanBounds.captured_witness p h sheet f raw (i := i) ok air
  exact ⟨captured,auth,corr,before captured.1.1.1.2.2.2⟩

#print axioms before
#print axioms captured_witness

end Fastpq.Security.PlanStorage
