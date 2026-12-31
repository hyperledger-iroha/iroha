import FastpqDeployAdmissionInput

/-! Nonvacuity of the dispatcher's descriptor and memory hypotheses.
Given a space outside the loaded images we can construct one caller
state for each pair of byte arrays and each digest. This construction
has no claim about how an upstream Rust caller allocates these buffers. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Space Locations)
open DeployNative (Frame OffImages OffLibrary)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DeployConsumer (Image)
open DecoderRefinement (writeLE little)
open ImportLoader (platform dyld)
set_option maxHeartbeats 1100000
set_option maxRecDepth 24000

variable {p s cache : Nat} {disk : Stack} {k sig : Bytes}

namespace Placement

def buffers (p : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : Stack :=
  let t := put (put m p (writeLE 8 (p+80))) (p+8) (writeLE 8 64)
  let u := put (put t (p+16) (writeLE 8 (p+32))) (p+24) (writeLE 8 33)
  let v := put (put u (p+32) [0]) (p+33) k
  put (put v (p+80) sig) (p+144) msg.toList

def registers (p : Nat) : Bank
  | 0 => p.toUInt64
  | 1 => (p+16).toUInt64
  | 2 => (p+144).toUInt64
  | 3 => 32
  | 8 => (p+224).toUInt64
  | _ => 0

def arrange (p s : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : CPU :=
  ⟨p+5776,pc s 0,registers p,buffers p m k sig msg⟩

theorem outside (m : Stack) (kw : k.length = 32) (sw : sig.length = 64) (msg : Hash)
    (i : Nat) (hi : i < p ∨ p+256 ≤ i) : buffers p m k sig msg i = m i := by
  have mw : msg.toList.length = 32 := by simp
  simp (disch := simp only [CompactFields.width,List.length_cons,List.length_nil,kw,sw,mw]; omega)
    only [buffers,WideStack.outside]

private theorem readback (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) (room : p+5792 < 2^64) :
    let t := buffers p m k sig msg
    little (get t p 8) = p+80 ∧ little (get t (p+8) 8) = 64 ∧
    little (get t (p+16) 8) = p+32 ∧ little (get t (p+24) 8) = 33 ∧
    t (p+32) = 0 ∧ get t (p+33) 32 = k ∧ get t (p+80) 64 = sig ∧
    get t (p+144) 32 = msg.toList := by
  have mw : msg.toList.length = 32 := by simp
  have word (x : Nat) (hx : x < 2^64) : little (writeLE 8 x) = x :=
    (DeployDalekMemory.littleWord _ _).trans (Nat.mod_eq_of_lt hx)
  have slot (t : Stack) (j x : Nat) : get (put t j (writeLE 8 x)) j 8 = writeLE 8 x :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  have tag (t : Stack) : put t (p+32) [0] (p+32) = 0 := by simp [put]
  simp (disch := first | omega |
      (simp only [CompactFields.width,List.length_cons,List.length_nil,kw,sw,mw]; omega))
    only [buffers,AffineFrame.apart,AffineFrame.read,WideStack.outside,tag,slot,word,and_self]

private theorem frame (gap : Space p s cache) :
    Frame (p+5776-528) s cache (set (registers p) 1 (p+80).toUInt64) := by
  have r := gap.room
  have al := gap.align
  have whole (x n : Nat) (lo : p ≤ x) (hi : x+n ≤ p+5792) : OffImages s cache x n := by
    have exe := gap.exe
    have lib := gap.lib
    have le : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    unfold OffImages OffLibrary
    omega
  have sigAt : ((set (registers p) 1 (p+80).toUInt64) 1).toNat = p+80 :=
    GuardPowerBytes.repr (by omega)
  have msgAt : ((set (registers p) 1 (p+80).toUInt64) 2).toNat = p+144 :=
    GuardPowerBytes.repr (by omega)
  refine ⟨by omega,by omega,by omega,whole _ _ (by omega) (by omega),by omega,
    by omega,by omega,whole _ _ (by omega) (by omega),whole _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

theorem incoming (gap : Space p s cache) (m : Stack) (kw : k.length = 32)
    (sw : sig.length = 64) (msg : Hash) :
    Incoming s cache (arrange p s m k sig msg) (p+32).toUInt64 (p+80).toUInt64 k sig msg := by
  have r := gap.room
  let a := arrange p s m k sig msg
  have x0 : (a.reg 0).toNat = p := GuardPowerBytes.repr (by omega)
  have x1 : (a.reg 1).toNat = p+16 := GuardPowerBytes.repr (by omega)
  have x2 : (a.reg 2).toNat = p+144 := GuardPowerBytes.repr (by omega)
  have kp : (p+32).toUInt64.toNat = p+32 := GuardPowerBytes.repr (by omega)
  have sp : (p+80).toUInt64.toNat = p+80 := GuardPowerBytes.repr (by omega)
  have height : a.sp = p+5776 := rfl
  obtain ⟨sd,sl,kd,kl,tag,key,signature,message⟩ := readback m kw sw msg r
  change Incoming s cache a _ _ k sig msg
  refine ⟨frame gap,⟨by omega,by omega,by omega,by omega,by omega,
    ?_,?_,?_,?_,?_⟩,by omega,by omega,?_,?_,?_,rfl⟩
  · rw [x0,sp]; exact sd
  · rw [x0]; exact sl
  · rw [x1,kp]; exact kd
  · rw [x1]; exact kl
  · rw [kp]; exact tag
  · rw [kp]; exact key
  · rw [sp]; exact signature
  · rw [x2]; exact message

end Placement

/-- Exhibit a descriptor call in the loaded image, preserving every
byte outside the input area. No verifier outcome is required. -/
theorem placed (ok : check fileSize disk = true) (l : Locations s cache) (gap : Space p s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      (∀ i, i < p ∨ p+256 ≤ i → a.mem i = m i) ∧ Image disk a.mem (a.sp-528-1216) s ∧
      Ready disk a.mem s cache ∧ a.pc = pc s 0 ∧ Incoming s cache a kp sp k sig msg := by
  obtain ⟨m,load,ready⟩ := DeployService.loaded (base ok) l initial fallback
  let a := Placement.arrange p s m k sig msg
  have kept : ∀ i, i < p ∨ p+256 ≤ i → a.mem i = m i := Placement.outside m kw sw msg
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have next : Ready disk a.mem s cache :=
    DeployBind.moved (base ok) l.page l.fit ready (fun i lo hi => kept i (by omega))
  have room := gap.room
  have al := gap.align
  have height : a.sp = p+5776 := rfl
  have lay : DeployConsumer.Layout (a.sp-528-1216) s := by
    refine ⟨⟨l.page,l.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  exact ⟨m,a,_,_,load,kept,⟨(DeployBind.accepted (base ok)).2.1,lay,next.1.text⟩,
    next,rfl,Placement.incoming gap m kw sw msg⟩

#print axioms Placement.outside
#print axioms Placement.incoming
#print axioms placed
end Fastpq.Security.DeployAdmission
