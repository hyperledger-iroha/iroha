import FastpqDeployOuterErrorTen
import FastpqDeployOuterErrorFive
import FastpqDeployOuterCaller

/-! Join the observed verifier failure to the first call whose return
is outside the conversion model. Tag 5 reads the secondary value from
this execution. Tag 10 uses the caller's result buffer at X29−128. -/
namespace Fastpq.Security.DeployFlow.OuterError
open GuardSave (CPU)
open IteratorMapping (Process)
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
set_option maxHeartbeats 1300000
set_option maxRecDepth 27500

def untilCall (s : Nat) (z : CPU) : Option CPU :=
  (run s z).bind fun b =>
    if b.pc = s+0x107e011bc then follow s b
    else (leave s b).bind (pass s)

/-- The destination byte excludes the three pair slots and the image.
The caller's 32-byte paired vector read must not wrap. -/
structure Room (s : Nat) (a : CPU) : Prop where
  fit : (dst a).toNat+32 ≤ 2^64
  saved : (dst a).toNat < a.sp-48 ∨ a.sp ≤ (dst a).toNat
  image : (dst a).toNat < s+0x100000000 ∨ s+0x118d08000 ≤ (dst a).toNat

noncomputable section
variable {a z : CPU} {disk : Stack} {s cache : Nat} {kp sigp : UInt64}
    {k sig : Bytes} {msg : Hash}

/-- Every failed signature gets as far as the conversion's own
tag-specific block, with no assumption about the eventual output area. -/
theorem rejected (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+CopyDigest.entry) (args : CopyDigest.Before s cache a kp sigp k sig msg)
    (slot : Slot s a) (no : verifyEd k msg sig = false)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ z b, Caller.run s cache u reg prior a = some z ∧
      z.sp = a.sp ∧ (∀ i, 19 ≤ i → i ≤ 29 → z.reg i = a.reg i) ∧
      z.pc = s+0x1019963e8 ∧ get z.mem (a.sp+160) 8 = writeLE 8 (ReturnPath.tag k sig msg) ∧
      run s z = some b ∧ Routed s (ReturnPath.tag k sig msg) z b ∧ ∃ h, Image disk b.mem h s := by
  obtain ⟨_,_,z,_,_,_,go,stack,regs,wr,_,dest,_⟩ :=
    Caller.evaluated (base ok) l img ready pos args slot u reg prior
  obtain ⟨h,im⟩ := Outer.current (base ok) l img ready pos args slot go
  have valid : ReturnPath.tag k sig msg = 5 ∨ ReturnPath.tag k sig msg = 10 := by
    rw [ReturnPath.tag,no]
    split <;> decide
  have depth := args.frame.deep
  have apart : a.sp-528-2576+3104 ≤ s+0x100000000 ∨
      s+0x118d08000 ≤ a.sp-528-2576 := args.frame.stack.1
  rw [no] at dest
  have next : z.pc = s+0x1019963e8 := dest
  obtain ⟨b,step,r,live⟩ := routed (t:=ReturnPath.tag k sig msg) im ok next (by omega) (by rw [stack]; exact slot.fits)
    (by omega) (by rw [stack]; exact wr) valid
  exact ⟨z,b,go,stack,regs,next,wr,step,r,h,live⟩

theorem boundary (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+CopyDigest.entry) (args : CopyDigest.Before s cache a kp sigp k sig msg)
    (slot : Slot s a) (no : verifyEd k msg sig = false)
    (room : ReturnPath.tag k sig msg = 10 → Room s a)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ z out, Caller.run s cache u reg prior a = some z ∧ untilCall s z = some out ∧
      ((ReturnPath.tag k sig msg = 10 ∧ out.pc = s+0x107c0de88 ∧ out.sp = a.sp ∧
        out.reg 8 = a.reg 19 ∧ (out.reg 0).toNat = a.sp+160 ∧
        (out.reg 30).toNat = s+0x101996414 ∧ out.mem (a.sp+160) = 5) ∨
       (ReturnPath.tag k sig msg = 5 ∧ out.sp = a.sp-96 ∧ out.reg 19 = dst a ∧
        ∃ b, run s z = some b ∧
          (if secondary z = 0 then Zero s z b out else Nonzero s (secondary z) b out))) := by
  obtain ⟨z,b,go,stack,regs,_,_,ran,r,h,live⟩ := rejected ok l img ready pos args slot no u reg prior
  have depth : 96 ≤ z.sp := by have := args.frame.deep; omega
  have fits : z.sp+192 ≤ 2^64 := by rw [stack]; exact slot.fits
  have ptr : dst z = dst a := by rw [dst,regs 29 (by decide) (by decide)]; rfl
  by_cases ten : ReturnPath.tag k sig msg = 10
  · have rr := room ten
    rw [ten] at r
    obtain ⟨c,leaveStep,back,im⟩ := returned live ok r depth (by rw [ptr,stack]; exact rr.saved)
      (by rw [ptr]; exact rr.image)
    obtain ⟨out,passStep,dest,sp,x8,x0,link,_,byte⟩ := passed im ok back fits (by rw [ptr]; exact rr.fit)
    have next : b.pc = s+0x107e0125c := r.next
    have diff : b.pc ≠ s+0x107e011bc := by omega
    rw [stack] at x0 byte
    refine ⟨z,out,go,?_,Or.inl ⟨ten,dest,sp.trans stack,
      x8.trans (regs 19 (by decide) (by decide)),x0,link,byte⟩⟩
    rw [untilCall,ran,Option.bind_some,DeployPhysical.otherwise diff,
      leaveStep,Option.bind_some,passStep]
  have valid : ReturnPath.tag k sig msg = 5 ∨ ReturnPath.tag k sig msg = 10 := by
    rw [ReturnPath.tag,no]
    split <;> decide
  have five := valid.resolve_right ten
  rw [five] at r
  obtain ⟨out,step,sp,x19,mode⟩ := followed live ok r depth fits
  have next : b.pc = s+0x107e011bc := r.next
  rw [r.stack,stack] at sp
  refine ⟨z,out,go,?_,Or.inr ⟨five,sp,x19.trans ptr,b,ran,mode⟩⟩
  rw [untilCall,ran,Option.bind_some,DeployStrictExit.selected next,step]

#print axioms rejected
#print axioms boundary
end
end Fastpq.Security.DeployFlow.OuterError
