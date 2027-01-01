import FastpqDeployFlowStore

/-! Prove the dispatcher left the caller text mapped after its result write. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (Point verifyEd)
open SourceAdmission (Hash)
open DeployAdmission
open DeployConsumer (Image Allowed)
open DeployPreserve (Visit ReturnedTo Completed Slot release visit)
set_option maxHeartbeats 1500000
set_option maxRecDepth 30000
noncomputable section

variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash}
  {a b t out z : CPU} {kp sigp : UInt64} {u : Work}
  {reg : Nat → ImportBinder.Bank} {prior : Process}

theorem finalImage (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (allow : Allowed k sig) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) :
    ∃ r, Wrote s cache u reg prior a (verifyEd k msg sig) r ∧
      ∃ height, Image disk r.final.mem height s := by
  obtain ⟨b,t,out,z,h,entry,corr,checked⟩ := tracked ok l img ready pos args allow u reg prior
  have pair_eq := corr.allExits out checked
  have ptr : out.reg 27 = t.reg 27 := congrArg Prod.fst pair_eq
  obtain ⟨y,fin,done,ret⟩ := DeployPreserve.returned l slot h ptr
  obtain ⟨_,c,_,⟨x,q,step,path⟩,post,addr,_⟩ := h
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨x',step',r⟩ := screened (callerBase ok) l ib rb c.position
    (Prepared.incoming args c) (recorded t u)
  have eq := Option.some.inj (step'.symm.trans step)
  subst x'
  have p := DeployPreserve.effect (callerBase ok) l r.image r.ready r.buffers path
  have loc : (z.reg 8).toNat = a.sp+160 := by
    rw [post.destination,ptr,addr]
    have := slot.fits
    exact GuardPowerBytes.repr (by omega)
  have iy : Image disk y.mem (x.sp-1216) s := by
    have lim : (if verifyEd k msg sig then 8 else 32 : Nat) ≤ 32 := by split <;> decide
    have away := slot.outside
    exact ⟨p.image.accepted,p.image.layout,
      p.image.text.afterReturn (fun i lo hi => done.written.outside i (by omega))⟩
  have image : Image disk fin.mem (x.sp-1216) s := by rw [done.restored.memory]; exact iy
  obtain ⟨_,_,_,_,_,_,ran⟩ := path
  refine ⟨⟨t,out,z,y,fin⟩,⟨?_,entry,checked,ran.returned.verdict,pair_eq,
    post.destination.trans (ptr.trans addr),post.branch,done.written,ret,corr.code⟩,
    x.sp-1216,image⟩
  unfold execute
  refine DeployWide.bindAt entry ?_
  refine DeployWide.bindAt checked ?_
  refine DeployWide.bindAt ran.resume ?_
  have branch : decide (z.pc = pc s 877) = verifyEd k msg sig := by
    rw [post.branch]
    cases verifyEd k msg sig <;> simp [pc]
  rw [branch]
  refine DeployWide.bindAt done.store ?_
  exact DeployWide.bindAt done.exitStep rfl

#print axioms finalImage
end
end Fastpq.Security.DeployFlow.ReturnPath
