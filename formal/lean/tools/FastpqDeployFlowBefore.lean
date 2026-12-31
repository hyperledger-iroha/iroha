import FastpqDeployFlowCopyDigest
import FastpqDeployPreservePlacement
import FastpqDeployPreserveCaller

/-! Exhibit a caller before the two digest loads. The input at X22+49,
the stack destination and the result slot are three separate ranges.
The loader determines the latter two byte strings, independently of the
chosen digest. This placement concerns an input, not its production. -/
namespace Fastpq.Security.DeployFlow.CopyDigest
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Space Locations)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployPreserve (Slot)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1000000
set_option maxRecDepth 24000

variable {p s cache : Nat} {disk : Stack} {k sig : Bytes}

namespace Witness

def memory (p : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : Stack :=
  let m := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  let m := put m (p+496) (0::k)
  let m := put m (p+544) sig
  let m := put m (p+5680) (writeLE 8 (p+496) ++ writeLE 8 33)
  put m (p+113) msg.toList

def arrange (p s : Nat) (m : Stack) (k sig : Bytes) (msg : Hash) : CPU :=
  let r := set (DeployPreserve.Placement.registers p) 22 (p+64).toUInt64
  ⟨p+5600,s+entry,r,memory p m k sig msg⟩

private theorem unchanged (m : Stack) (kw : k.length = 32) (sw : sig.length = 64) (msg : Hash)
    (i : Nat) (hi : i < p+113 ∨ p+5696 ≤ i) : memory p m k sig msg i = m i := by
  have mw : msg.toList.length = 32 := by simp
  simp (disch := simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,mw]; omega)
    only [memory,WideStack.outside]

private theorem readback (p : Nat) (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    let t := memory p m k sig msg
    get t (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64 ∧
    get t (p+5680) 16 = writeLE 8 (p+496) ++ writeLE 8 33 ∧
    get t (p+496) 33 = 0::k ∧ get t (p+544) 64 = sig ∧ get t (p+113) 32 = msg.toList := by
  have mw : msg.toList.length = 32 := by simp
  have pair (t : Stack) (x y z : Nat) :
      get (put t x (writeLE 8 y ++ writeLE 8 z)) x 16 = writeLE 8 y ++ writeLE 8 z :=
    AffineFrame.read _ _ _ _ rfl
  have tag (t : Stack) (x : Nat) : get (put t x (0::k)) x 33 = 0::k :=
    AffineFrame.read _ _ _ _ (by rw [List.length_cons,kw])
  simp (disch := first | omega |
      (simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,mw]; omega))
    only [memory,AffineFrame.apart,AffineFrame.read,pair,tag,and_self]

private theorem before (gap : Space p s cache) (m : Stack) (kw : k.length = 32)
    (sw : sig.length = 64) (msg : Hash) :
    Before s cache (arrange p s m k sig msg) (p+496).toUInt64 (p+544).toUInt64 k sig msg := by
  let a := arrange p s m k sig msg
  have room := gap.room
  have height : a.sp = p+5600 := rfl
  have x20 : (a.reg 20).toNat = p+16 := GuardPowerBytes.repr (by omega)
  have x22 : (a.reg 22).toNat = p+64 := GuardPowerBytes.repr (by omega)
  have kp : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  have sp : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  obtain ⟨sd,kd,tag,signature,digest⟩ := readback p m kw sw msg
  change Before s cache a _ _ k sig msg
  refine ⟨?_,by omega,by omega,by omega,by omega,by omega,?_,?_,?_,?_,by omega,?_,
    by omega,by omega,by omega⟩
  · exact DeployAdmission.reframe (DeployPreserve.Placement.prepared gap m kw sw msg).frame rfl rfl
  · rw [x20,sp]; exact sd
  · rw [height,kp]; exact kd
  · rw [kp]; exact tag
  · rw [sp]; exact signature
  · rw [x22]; exact digest
end Witness

theorem beforePlaced (ok : check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Image disk a.mem (a.sp-528-1216) s ∧ Ready disk a.mem s cache ∧ a.pc = s+entry ∧
      Before s cache a kp sigp k sig msg ∧ Slot s a ∧
      get a.mem (a.sp+160) 32 = get m (a.sp+160) 32 ∧
      get a.mem (a.sp+112) 32 = get m (a.sp+112) 32 := by
  obtain ⟨p,gap⟩ := DeployService.space s cache
  have checked := DeployAdmission.base (DeployAdmission.callerBase (base ok))
  obtain ⟨m,load,ready⟩ := DeployService.loaded checked l initial fallback
  let a := Witness.arrange p s m k sig msg
  have kept : ∀ i, i < p+113 ∨ p+5696 ≤ i → a.mem i = m i := Witness.unchanged m kw sw msg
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
  have untouched (offset : Nat) (lo : 96 ≤ offset) :
      get a.mem (a.sp+offset) 32 = get m (a.sp+offset) 32 := by
    apply List.map_congr_left
    intro i _
    exact kept _ (by omega)
  exact ⟨m,a,_,_,load,⟨(DeployBind.accepted checked).2.1,lay,next.1.text⟩,
    next,rfl,Witness.before gap m kw sw msg,⟨by omega,by omega⟩,
    untouched 160 (by decide),untouched 112 (by decide)⟩

#print axioms beforePlaced
end Fastpq.Security.DeployFlow.CopyDigest
