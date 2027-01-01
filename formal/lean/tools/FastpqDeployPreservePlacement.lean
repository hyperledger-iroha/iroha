import FastpqDeployAdmissionPrepared

/-! Place the raw transaction caller, before its five argument moves and
BL. SP+160 through SP+191 fit at the top of the available region.
The input writes stop at SP+143, leaving all result bytes unchanged. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission (Prepared Ready callerCheck callerBase callerEntry)
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Space Locations)
open DeployNative (Frame OffImages OffLibrary)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DeployConsumer (Image)
open DecoderRefinement (writeLE)
open ImportLoader (platform dyld)
set_option maxHeartbeats 1100000
set_option maxRecDepth 24000

variable {p s cache : Nat} {disk : Stack} {k sig : Bytes}

namespace Placement

def inputs (p : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : Stack :=
  let m := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  let m := put m (p+496) (0::k)
  let m := put m (p+544) sig
  let m := put m (p+5680) (writeLE 8 (p+496) ++ writeLE 8 33)
  put m (p+5712) msg.toList

def registers (p : Nat) : Bank := fun i => if i = 20 then (p+16).toUInt64 else 0

def arrange (p s : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : CPU :=
  ⟨p+5600,s+callerEntry,registers p,inputs p m k sig msg⟩

theorem outside (m : Stack) (kw : k.length = 32) (sw : sig.length = 64) (msg : Hash)
    (i : Nat) (hi : i < p ∨ p+5744 ≤ i) : inputs p m k sig msg i = m i := by
  have mw : msg.toList.length = 32 := by simp
  simp (disch := simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,mw]; omega)
    only [inputs,WideStack.outside]

private theorem readback (p : Nat) (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    let t := inputs p m k sig msg
    get t (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64 ∧
    get t (p+5680) 16 = writeLE 8 (p+496) ++ writeLE 8 33 ∧
    get t (p+496) 33 = 0::k ∧ get t (p+544) 64 = sig ∧ get t (p+5712) 32 = msg.toList := by
  have mw : msg.toList.length = 32 := by simp
  have pair (t : Stack) (x y z : Nat) :
      get (put t x (writeLE 8 y ++ writeLE 8 z)) x 16 = writeLE 8 y ++ writeLE 8 z :=
    AffineFrame.read _ _ _ _ rfl
  have tag (t : Stack) (x : Nat) : get (put t x (0::k)) x 33 = 0::k :=
    AffineFrame.read _ _ _ _ (by rw [List.length_cons,kw])
  simp (disch := first | omega |
      (simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,mw]; omega))
    only [inputs,AffineFrame.apart,AffineFrame.read,pair,tag,and_self]

private theorem frame (gap : Space p s cache) :
    Frame (p+5600-528) s cache
      (set (set (registers p) 1 (p+544).toUInt64) 2 (p+5712).toUInt64) := by
  have room := gap.room
  have align := gap.align
  have whole (x n : Nat) (lo : p ≤ x) (hi : x+n ≤ p+5792) : OffImages s cache x n := by
    have exe := gap.exe
    have lib := gap.lib
    have le : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    unfold OffImages OffLibrary
    omega
  let r := set (set (registers p) 1 (p+544).toUInt64) 2 (p+5712).toUInt64
  have sigAt : (r 1).toNat = p+544 := GuardPowerBytes.repr (by omega)
  have msgAt : (r 2).toNat = p+5712 := GuardPowerBytes.repr (by omega)
  change Frame _ s cache r
  refine ⟨by omega,by omega,by omega,whole _ _ (by omega) (by omega),by omega,
    by omega,by omega,whole _ _ (by omega) (by omega),whole _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

theorem prepared (gap : Space p s cache) (m : Stack) (kw : k.length = 32)
    (sw : sig.length = 64) (msg : Hash) :
    Prepared s cache (arrange p s m k sig msg) (p+496).toUInt64 (p+544).toUInt64 k sig msg := by
  let a := arrange p s m k sig msg
  have room := gap.room
  have height : a.sp = p+5600 := rfl
  have x20 : (a.reg 20).toNat = p+16 := GuardPowerBytes.repr (by omega)
  have kp : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  have sp : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  obtain ⟨sd,kd,tag,signature,message⟩ := readback p m kw sw msg
  change Prepared s cache a _ _ k sig msg
  refine ⟨frame gap,by omega,by omega,by omega,by omega,by omega,?_,?_,?_,?_,?_⟩
  · rw [x20,sp]; exact sd
  · rw [height,kp]; exact kd
  · rw [kp]; exact tag
  · rw [sp]; exact signature
  · rw [height]; exact message
end Placement

/-- Exhibit the pre-call CPU and preserve the loaded bytes of its
future output area. This is an existence result for a chosen placement. -/
theorem placed (ok : callerCheck disk = true) (l : Locations s cache) (gap : Space p s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      (∀ i, i < p ∨ p+5744 ≤ i → a.mem i = m i) ∧ Image disk a.mem (a.sp-528-1216) s ∧
      Ready disk a.mem s cache ∧ a.pc = s+callerEntry ∧ Prepared s cache a kp sigp k sig msg ∧
      a.sp+192 ≤ 2^64 ∧ (a.sp+192 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp+160) ∧
      get a.mem (a.sp+160) 32 = get m (a.sp+160) 32 := by
  have checked := DeployAdmission.base (callerBase ok)
  obtain ⟨m,load,ready⟩ := DeployService.loaded checked l initial fallback
  let a := Placement.arrange p s m k sig msg
  have kept : ∀ i, i < p ∨ p+5744 ≤ i → a.mem i = m i := Placement.outside m kw sw msg
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have next : Ready disk a.mem s cache :=
    DeployBind.moved checked l.page l.fit ready (fun i lo hi => kept i (by omega))
  have room := gap.room
  have al := gap.align
  have height : a.sp = p+5600 := rfl
  have lay : DeployConsumer.Layout (a.sp-528-1216) s := by
    refine ⟨⟨l.page,l.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  refine ⟨m,a,_,_,load,kept,⟨(DeployBind.accepted checked).2.1,lay,next.1.text⟩,
    next,rfl,Placement.prepared gap m kw sw msg,by omega,by omega,?_⟩
  apply List.map_congr_left
  intro i _
  exact kept _ (by omega)

#print axioms Placement.outside
#print axioms Placement.prepared
#print axioms placed
end Fastpq.Security.DeployPreserve
