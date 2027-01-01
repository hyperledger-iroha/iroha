import FastpqDeployOuterRun

/-! Connect the caller's first success branch to the outer result byte.
The dispatcher tag remains in its separate 32-byte stack slot. -/
namespace Fastpq.Security.DeployFlow.Outer
open IteratorMapping (Process)
open GuardSave (CPU)
open DeployVerify (Work)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployService (Locations)
open DeployPreserve (Slot)
open SignatureInput (verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open WideStack (Stack get)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1400000
set_option maxRecDepth 33000
noncomputable section

variable {s cache h : Nat} {disk : Stack} {a z out : CPU}
  {kp sigp : UInt64} {k sig : Bytes} {msg : Hash}

/-- The same executable image survives the copy, dispatcher and first
inspection. This also applies to the failure branch. -/
theorem current (ok : Caller.check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+CopyDigest.entry) (args : CopyDigest.Before s cache a kp sigp k sig msg)
    (slot : Slot s a) {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}
    (go : Caller.run s cache u reg prior a = some z) :
    ∃ h, Image disk z.mem h s := by
  obtain ⟨pre,post⟩ := Caller.checked ok
  obtain ⟨b,c⟩ := CopyDigest.staged pre img ready pos args
  have sb : Slot s b := by
    constructor
    · rw [c.stack]; exact slot.fits
    · rw [c.stack]; exact slot.outside
  obtain ⟨fin,t,call,_,read,mem,_⟩ :=
    ReturnPath.readback post l c.img c.ready c.pos c.prepared sb u reg prior
  obtain ⟨h,im⟩ := ReturnPath.text (Inspect.base post) l c.img c.ready c.pos c.prepared sb call
  rw [Caller.run,c.run,Option.bind_some,read] at go
  rw [← Option.some.inj go,mem]
  exact ⟨h,im⟩

theorem Room.kept (room : Room s a) (stack : z.sp = a.sp) (ptr : z.reg 19 = a.reg 19) :
    Room s z := by
  constructor
  · rw [stack]; exact room.fits
  · rw [ptr]; exact room.away
  · rw [ptr,stack]; exact room.slot
  · rw [ptr,stack]; exact room.saved

theorem Outcome.keeps (r : Outcome s z out) (room : Room s z)
    (im : Image disk z.mem h s) :
    get out.mem (z.sp+160) 8 = get z.mem (z.sp+160) 8 ∧ Image disk out.mem h s := by
  have := room.slot
  have away := room.away
  refine ⟨?_,im.accepted,im.layout,im.text.afterReturn (fun i lo hi => r.outside i (by omega))⟩
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact r.outside _ (by omega)

theorem accepted (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+CopyDigest.entry) (args : CopyDigest.Before s cache a kp sigp k sig msg)
    (slot : Slot s a) (room : Room s a) (yes : verifyEd k msg sig = true)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ z out, Caller.run s cache u reg prior a = some z ∧ z.pc = s+entry ∧
      z.sp = a.sp ∧ (∀ i, 19 ≤ i → i ≤ 29 → z.reg i = a.reg i) ∧
      run s z = some out ∧ Outcome s z out ∧ out.mem (a.reg 19).toNat = 255 ∧
      get out.mem (a.sp+160) 8 = writeLE 8 0xffffffffffffffff ∧ ∃ h, Image disk out.mem h s := by
  obtain ⟨_,_,z,_,_,_,go,stack,regs,wr,_,dest,_⟩ :=
    Caller.evaluated (base ok) l img ready pos args slot u reg prior
  obtain ⟨h,im⟩ := current (base ok) l img ready pos args slot go
  have ptr := regs 19 (by decide) (by decide)
  have rz := room.kept stack ptr
  rw [yes] at dest
  have atEntry : z.pc = s+entry := dest
  obtain ⟨t,step,r⟩ := completed ok l im atEntry rz
  obtain ⟨keep,after⟩ := r.keeps rz im
  rw [stack] at keep
  rw [(ReturnPath.success ..).mpr yes] at wr
  exact ⟨z,t,go,atEntry,stack,regs,step,r,by rw [← ptr]; exact r.byte,keep.trans wr,h,after⟩

#print axioms current
#print axioms Room.kept
#print axioms Outcome.keeps
#print axioms accepted
end
end Fastpq.Security.DeployFlow.Outer
