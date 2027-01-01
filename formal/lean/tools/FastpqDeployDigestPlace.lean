import FastpqDeployDigestInput
import FastpqDeployOuterRun

/-! A post-finalizer placement in a gap disjoint from both images.
The eight restored values and descriptors are inputs to the continuation.
P is p+5152 and F is p+4368. All initial writes end before P+112. -/
namespace Fastpq.Security.DeployFlow.Digest
open GuardSave (CPU Bank)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Space Locations)
open DeployNative (Frame OffImages OffLibrary)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DecoderRefinement (writeLE)
open ImportLoader (platform dyld)
set_option maxHeartbeats 1400000
set_option maxRecDepth 25000
variable {p s cache : Nat} {disk : Stack} {k sig : Bytes}

namespace Witness

def memory (p s : Nat) (m : Stack) (k sig : Bytes) (h : Hash) : Stack :=
  let m := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  let m := put m (p+496) (0::k)
  let m := put m (p+544) sig
  let m := put m (p+4576) h.toList
  let m := put m (p+4880) (writeLE 8 (p+5264))
  let m := put m (p+4888) (writeLE 8 (p+496))
  let m := put m (p+4904) (writeLE 8 (p+5312))
  let m := put m (p+4920) (writeLE 8 (s+bridge))
  let m := put m (p+5120) (writeLE 8 (p+16))
  let m := put m (p+5128) (writeLE 8 (p+5600))
  let m := put m (p+5136) (writeLE 8 (p+5504))
  let m := put m (p+5144) (writeLE 8 (s+inspect))
  put m (p+5232) (writeLE 8 (p+496) ++ writeLE 8 33)

def arrange (p s : Nat) (m : Stack) (k sig : Bytes) (h : Hash) : CPU :=
  let r : Bank := fun i =>
    if i = 19 then (p+4928).toUInt64 else if i = 20 then (p+4368).toUInt64 else
    if i = 21 then 255 else if i = 23 then 33 else 0
  ⟨p+4368,s+entry,r,memory p s m k sig h⟩

private theorem unchanged (m : Stack) (kw : k.length = 32) (sw : sig.length = 64) (h : Hash)
    (i : Nat) (hi : i < p ∨ p+5248 ≤ i) : memory p s m k sig h i = m i := by
  have hw : h.toList.length = 32 := by simp
  simp (disch := simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,hw]; omega)
    only [memory,WideStack.outside]

private theorem readback (p s : Nat) (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) :
    let t := memory p s m k sig h
    get t (p+4576) 32 = h.toList ∧
    load t (p+4920) = (s+bridge).toUInt64 ∧ load t (p+4904) = (p+5312).toUInt64 ∧
    load t (p+4880) = (p+5264).toUInt64 ∧ load t (p+4888) = (p+496).toUInt64 ∧
    load t (p+5144) = (s+inspect).toUInt64 ∧ load t (p+5136) = (p+5504).toUInt64 ∧
    load t (p+5128) = (p+5600).toUInt64 ∧ load t (p+5120) = (p+16).toUInt64 ∧
    get t (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64 ∧
    get t (p+5232) 16 = writeLE 8 (p+496) ++ writeLE 8 33 ∧
    get t (p+496) 33 = 0::k ∧ get t (p+544) 64 = sig := by
  have hw : h.toList.length = 32 := by simp
  have pair (t : Stack) (x y z : Nat) :
      get (put t x (writeLE 8 y ++ writeLE 8 z)) x 16 = writeLE 8 y ++ writeLE 8 z :=
    AffineFrame.read _ _ _ _ rfl
  have tag (t : Stack) (x : Nat) : get (put t x (0::k)) x 33 = 0::k :=
    AffineFrame.read _ _ _ _ (by rw [List.length_cons,kw])
  have rd (t : Stack) (x y : Nat) : get (put t x (writeLE 8 y)) x 8 = writeLE 8 y :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  have repr (n : Nat) : (DecoderRefinement.little (writeLE 8 n)).toUInt64 = n.toUInt64 := by
    rw [DeployDalekMemory.littleWord]
    apply UInt64.toNat_inj.mp
    simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod]
  simp (disch := first | omega |
      (simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,hw]; omega))
    only [memory,load,AffineFrame.apart,AffineFrame.read,pair,tag,rd,repr,and_self]

private theorem frame (gap : Space p s cache) :
    Frame (p+5152-528) s cache (pointers (p+5152) (p+544).toUInt64) := by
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
  let r := pointers (p+5152) (p+544).toUInt64
  have sigAt : (r 1).toNat = p+544 := GuardPowerBytes.repr (by omega)
  have msgAt : (r 2).toNat = p+5264 := GuardPowerBytes.repr (by omega)
  change Frame _ s cache r
  refine ⟨by omega,by omega,by omega,whole _ _ (by omega) (by omega),by omega,
    by omega,by omega,whole _ _ (by omega) (by omega),whole _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

end Witness

theorem placed (ok : Caller.check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sigp tx dst : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Input disk s cache a kp sigp tx dst k sig h ∧
      Outer.Room s ⟨a.sp+784,0,fun _ => dst,a.mem⟩ ∧
      get a.mem (a.sp+784+160) 33 = get m (a.sp+784+160) 33 ∧
      get a.mem (a.sp+784+112) 32 = get m (a.sp+784+112) 32 := by
  obtain ⟨p,gap⟩ := DeployService.space s cache
  have checked := DeployAdmission.base
    (DeployAdmission.callerBase (CopyDigest.base (Caller.checked ok).1))
  obtain ⟨m,loaded,ready⟩ := DeployService.loaded checked l initial fallback
  let a := Witness.arrange p s m k sig h
  have kept : ∀ i, i < p ∨ p+5248 ≤ i → a.mem i = m i := Witness.unchanged m kw sw h
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have next : Ready disk a.mem s cache :=
    DeployBind.moved checked l.page l.fit ready (fun i lo hi => kept i (by omega))
  have room := gap.room
  have al := gap.align
  have height : a.sp = p+4368 := rfl
  have lay : DeployConsumer.Layout (a.sp+784-528-1216) s := by
    refine ⟨⟨l.page,l.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have untouched (offset n : Nat) (lo : 96 ≤ offset) :
      get a.mem (a.sp+784+offset) n = get m (a.sp+784+offset) n := by
    apply List.map_congr_left
    intro i _
    exact kept _ (by omega)
  have key : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  have sigp : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  have tx : (p+16).toUInt64.toNat = p+16 := GuardPowerBytes.repr (by omega)
  have dst : (p+5600).toUInt64.toNat = p+5600 := GuardPowerBytes.repr (by omega)
  refine ⟨m,a,(p+496).toUInt64,(p+544).toUInt64,(p+16).toUInt64,(p+5600).toUInt64,
    loaded,?_,?_,untouched 160 33 (by decide),untouched 112 32 (by decide)⟩
  · obtain ⟨raw,lr,op,cp,kp,outer,fp,result,tr,sd,kd,tag,signature⟩ := Witness.readback p s m kw sw h
    refine ⟨⟨(DeployBind.accepted checked).2.1,lay,next.1.text⟩,next,rfl,
      by omega,by omega,by omega,?_,?_,rfl,rfl,raw,lr,op,cp,kp,outer,fp,result,tr,
      Witness.frame gap,by omega,by omega,by omega,by omega,by omega,?_,?_,?_,?_⟩
    · exact GuardPowerBytes.repr (by omega)
    · exact GuardPowerBytes.repr (by omega)
    · rw [tx,sigp]; exact sd
    · rw [key]; exact kd
    · rw [key]; exact tag
    · rw [sigp]; exact signature
  · constructor <;> dsimp only <;> omega

#print axioms placed
end Fastpq.Security.DeployFlow.Digest
