import FastpqDeployPreserveReturn
import FastpqDeployPreserveBoundary

/-! Track the result address at the dispatcher return. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open DeployConsumerFrame (Intact)
open SignatureInput (Point verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1800000
set_option maxRecDepth 29000
noncomputable section
variable {disk : Stack} {s cache : Nat} {a : CPU}
  {k sig : Bytes} {msg : Hash} {kp sigp : UInt64}

structure Slot (s : Nat) (a : CPU) : Prop where
  fits : a.sp+192 ≤ 2^64
  outside : a.sp+192 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp+160

def ReturnedTo (s : Nat) (a : CPU) (success : Bool) (fin : CPU) : Prop :=
  fin.pc = s+0x1019963dc ∧ fin.sp = a.sp ∧
    (∀ i, 19 ≤ i → i ≤ 29 → fin.reg i = a.reg i) ∧
    get fin.mem (a.sp+160) 8 = DecoderRefinement.writeLE 8
      (if success then 0xffffffffffffffff else 10)

def Visit (disk : Stack) (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (k sig : Bytes) (msg : Hash) (a b t out z : CPU) : Prop :=
  call s a = some b ∧ Called s a b ∧ Evaluation disk s cache u reg prior k sig msg b z ∧
    (∃ x q, screen s u b = some x ∧ Path disk s cache u reg prior k sig msg q x t out z) ∧
    After s (verifyEd k msg sig) b t out z ∧
    t.reg 27 = (a.sp+160).toUInt64 ∧ out.reg 27 = u.volatile 27

theorem visit (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (allow : Allowed k sig) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ b t out z, Visit disk s cache u reg prior k sig msg a b t out z := by
  obtain ⟨b,go,c,input⟩ := prepared img ok pos args
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨z,ev⟩ := evaluated (callerBase ok) l ib rb c.position input u reg prior
  obtain ⟨x,q,t,out,step,r,_,path⟩ := ev.proceed allow
  have post := after_run (callerBase ok) l ib rb c.position input allow step r path
  refine ⟨b,t,out,z,go,c,ev,⟨x,q,step,path⟩,post,post.argument.trans c.x8,?_⟩
  obtain ⟨_,_,_,_,_,_,ran⟩ := path
  exact ran.returned.x27

theorem returned {u reg prior b t out z} (l : Locations s cache) (slot : Slot s a)
    (run : Visit disk s cache u reg prior k sig msg a b t out z)
    (holds : out.reg 27 = t.reg 27) :
    ∃ y fin, Completed s (verifyEd k msg sig) b z y fin ∧ ReturnedTo s a (verifyEd k msg sig) fin := by
  obtain ⟨_,c,_,_,post,ptr,_⟩ := run
  have room := slot.fits
  have dest : (out.reg 27).toNat = a.sp+160 := by
    rw [holds,ptr,Nat.toUInt64,UInt64.toNat_ofNat']
    exact Nat.mod_eq_of_lt (by omega)
  have link : (b.reg 30).toNat = s+0x1019963dc := by
    have : s+0x118d08000 ≤ 2^64 := l.fit
    rw [c.lr,Nat.toUInt64,UInt64.toNat_ofNat']
    exact Nat.mod_eq_of_lt (by omega)
  have outOK : Output s (out.reg 27) := by
    have := slot.outside
    unfold Output
    rw [dest]
    omega
  have apart : Apart b (out.reg 27) := by
    apply Or.inr
    rw [dest,c.stack]
    omega
  obtain ⟨y,fin,d⟩ := post.finish outOK apart
  refine ⟨y,fin,d,d.restored.position.trans link,d.restored.stack.trans c.stack,?_,?_⟩
  · exact fun i lo hi => (d.restored.registers i lo (by omega)).trans (c.regs i lo hi)
  · rw [← dest,← post.destination]; exact d.tag

/-- A selected bank witnesses feasibility. The choice of bank
does not establish native preservation. -/
theorem feasible (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (allow : Allowed k sig) (u : Work)
    (reg : Nat → ImportBinder.Bank) (prior : Process) :
    let w := replace27 u (a.sp+160).toUInt64
    ∃ b t out z y fin, Visit disk s cache w reg prior k sig msg a b t out z ∧
      Completed s (verifyEd k msg sig) b z y fin ∧ ReturnedTo s a (verifyEd k msg sig) fin := by
  let w := replace27 u (a.sp+160).toUInt64
  obtain ⟨b,t,out,z,h⟩ := visit ok l img ready pos args allow w reg prior
  have ptr := h.2.2.2.2.2
  have eq : out.reg 27 = t.reg 27 := ptr.2.trans ptr.1.symm
  obtain ⟨y,fin,done⟩ := returned l slot h eq
  exact ⟨b,t,out,z,y,fin,h,done⟩

#print axioms visit
#print axioms returned
#print axioms feasible
end
end Fastpq.Security.DeployPreserve
