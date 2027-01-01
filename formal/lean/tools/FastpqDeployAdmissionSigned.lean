import FastpqDeployAdmissionExecute
import FastpqDeployAdmissionPrepared

/-! Join the transaction-shaped caller to the submitted envelope.
The caller theorem starts before the six argument instructions. It
requires the digest bytes and the two slice descriptors in memory.
The placement lemma separately witnesses dispatcher feasibility. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open SignatureInput (Point verifyEd)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
open DeployWire (Reads signedMessage Submitted)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1800000
set_option maxRecDepth 30000
noncomputable section

variable {raw : Bytes} {e : Envelope} {d : Evidence}

theorem reads {t : CPU} {q : Point} (form : DeployWire.Layout raw e)
    (args : Inputs t e.key e.signature (signedMessage raw e.payload.length) q) :
    Reads raw e.payload.length t := by
  obtain ⟨_,_,key⟩ := DeployVerify.unpack args.key form.valid.2.2
  refine ⟨?_,?_,args.message,args.length⟩
  · intro i h
    rw [form.signature i h,← args.signature]
    exact DeployWire.byteAt h
  · intro i h
    rw [form.key i h,← key]
    exact DeployWire.byteAt h

theorem authentic (bound : SignatureRoute.Bound raw d) (seen : Submitted raw d e) :
    verifyEd e.key (signedMessage raw e.payload.length) e.signature = true := by
  obtain ⟨env,wire,_,sig,k,_,pass,_⟩ := bound.signed
  have same := Option.some.inj (wire.symm.trans seen.decoded)
  subst env
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := bound.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have yes := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at yes
  rw [seen.message]
  exact yes

/-- The caller, dispatcher, packed-key entry and return all refer
to the same run and the original signed bytes. The indirect result
store uses the returned X27. Equality to the original result address
is needed only to identify that store with the caller's slot. -/
def Reached (raw : Bytes) (e : Envelope) : Prop :=
  let msg := signedMessage raw e.payload.length
  ∀ disk, callerCheck disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp, Image disk a.mem (a.sp-528-1216) s → Ready disk a.mem s cache →
    a.pc = s+callerEntry → Prepared s cache a kp sigp e.key e.signature msg →
    ∀ (u : Work) reg prior, ∃ b z x q t out,
      call s a = some b ∧ Called s a b ∧ Incoming s cache b kp sigp e.key e.signature msg ∧
      Evaluation disk s cache u reg prior e.key e.signature msg b z ∧
      screen s u b = some x ∧ Screened disk s cache b x e.key e.signature msg ∧
      Path disk s cache u reg prior e.key e.signature msg q x t out z ∧
      t.reg 27 = b.reg 8 ∧ Reads raw e.payload.length t ∧
      (∀ owner, Mir t e.key e.signature msg q owner) ∧
      (out.reg 0).toNat%256 = 255 ∧ z.pc = pc s 877 ∧
      (u.volatile 27 = b.reg 8 → Output s (b.reg 8) →
        ∃ y, result s true z = some y ∧ y.pc = pc s 67 ∧
          get y.mem (b.reg 8).toNat 8 = DecoderRefinement.writeLE 8 0xffffffffffffffff)

theorem reached (form : DeployWire.Layout raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Reached raw e := by
  intro disk ok s cache l a kp sigp img ready pos args u reg prior
  obtain ⟨b,enter,c,input⟩ := prepared img ok pos args
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨z,ev⟩ := evaluated (callerBase ok) l ib rb c.position input u reg prior
  obtain ⟨q',point,_,nz,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨x,q,t,out,exe,r,_,run⟩ := ev.proceed ⟨⟨q',point⟩,nz⟩
  refine ⟨b,z,x,q,t,out,enter,c,input,ev,exe,r,run,?_⟩
  obtain ⟨f,g,_,built,_,packed,ran⟩ := run
  refine ⟨ran.saved.trans ((congrFun packed.regs 27).trans
    ((built.regs 27 (by decide) (by decide)).trans r.pointer)),reads form ran.inputs,
    ran.mir,ran.returned.verdict.mpr yes,ev.verdict.mpr yes,?_⟩
  intro restored dest
  obtain ⟨y,store,w⟩ := ran.write (by rw [restored]; exact dest)
  rw [yes] at store w
  have tag := w.tag
  rw [ran.pointer,restored] at tag
  exact ⟨y,store,w.next,tag⟩

structure Certified (raw : Bytes) (e : Envelope) : Prop where
  authentic : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true
  possible : Realizable e.key e.signature (signedMessage raw e.payload.length)
  caller : Reached raw e

theorem certified (bound : SignatureRoute.Bound raw d) (seen : Submitted raw d e) :
    Certified raw e := by
  have yes := authentic bound seen
  obtain ⟨_,point,width,_⟩ := SignatureInput.terms.mp yes
  exact ⟨yes,realizable (SignatureInput.strict point).1 width _,reached seen.form yes⟩

#print axioms reads
#print axioms authentic
#print axioms reached
#print axioms certified
end
end Fastpq.Security.DeployAdmission
