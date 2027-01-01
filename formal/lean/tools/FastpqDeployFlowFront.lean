import FastpqDeployFlowProject
import FastpqDeployPreserveCaller

/-! Evaluate the caller through the BL at word 867 before running the
verifier. The input to that BL has the image, stack and borrowed data
needed for the result-register calculation. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (Point)
open SourceAdmission (Hash)
open DeployMach (fileSize)
open DeployAdmission
open DeployConsumer (Image Allowed)
open DeployPreserve (Visit)
set_option maxHeartbeats 1600000
set_option maxRecDepth 27000
noncomputable section

/-- Stop if the key or R screen takes either rejection branch. -/
def enter (s : Nat) (u : Work) (a : CPU) : Option CPU := do
  let b ← call s a
  let x ← screen s u b
  guard (x.pc = pc s 315)
  let c ← construct s x u.slots u.scratch u.regs
  let d ← pack s c
  DeployConsumer.send s d

variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash} {q : Point}
  {a b x t out z : CPU} {kp sigp : UInt64} {u : Work}
  {reg : Nat → ImportBinder.Bank} {prior : Process}

theorem independent (s : Nat) (a t : CPU) (u : Work) :
    enter s (recorded t u) a = enter s u a := rfl

theorem atPath (ok : DeployAdmission.check fileSize disk = true) (l : Locations s cache)
    (r : Screened disk s cache b x k sig msg)
    (path : Path disk s cache u reg prior k sig msg q x t out z) :
    Corresponds s cache t u reg prior := by
  obtain ⟨c,d,_,built,_,copy,ran⟩ := path
  have xc : Preserved x c := fun i hi => built.outside i (by omega)
  have buf := kept r.buffers built.stack (fun i lo hi => built.regs i (by omega) (by omega)) xc
  have rc := (preserved ok l r.ready r.buffers.frame xc).1
  have cd : Preserved c d := fun i hi => copy.outside i (by omega)
  have db := kept buf copy.stack (fun i _ _ => congrFun copy.regs i) cd
  have rd := (preserved ok l rc buf.frame cd).1
  have eq := Option.some.inj (ran.call.symm.trans (sent copy.image ok copy.position))
  have id : Image disk d.mem (d.sp-1216) s := by rw [copy.stack]; exact copy.image
  have input := ran.inputs
  rw [eq] at input ⊢
  exact corresponds (t:=target s d) (base ok) l id rd db.frame input u reg prior

theorem atCall (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (args : Prepared s cache a kp sigp k sig msg) (allow : Allowed k sig)
    (run : Visit disk s cache u reg prior k sig msg a b t out z) :
    enter s u a = some t ∧ Corresponds s cache t u reg prior := by
  obtain ⟨go,c,_,⟨x,q,step,path⟩,_⟩ := run
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨x',step',r⟩ := screened (callerBase ok) l ib rb c.position (Prepared.incoming args c) u
  have same := Option.some.inj (step'.symm.trans step)
  subst x'
  refine ⟨?_,atPath (callerBase ok) l r path⟩
  have pos := (enters r).mpr allow
  obtain ⟨_,_,make,_,move,_,ran⟩ := path
  simp only [enter,go,step,Option.bind_eq_bind,Option.bind_some,pos,guard,↓reduceIte,
    Option.pure_def,make,move,ran.call]

#print axioms independent
#print axioms atPath
#print axioms atCall
end
end Fastpq.Security.DeployFlow.ReturnPath
