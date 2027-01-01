import FastpqDeployDigestRun

/-! Discharge the previously supplied X22+49 digest premise from the
raw finalizer bytes, the saved registers and the executed stores. -/
namespace Fastpq.Security.DeployFlow.Digest
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployPreserve (Slot)
set_option maxHeartbeats 1900000
set_option maxRecDepth 32000

variable {s cache : Nat} {disk : Stack} {a : CPU}
  {kp sigp tx dst : UInt64} {k sig : Bytes} {h : Hash}

theorem registers (x : Input disk s cache a kp sigp tx dst k sig h) :
    let c := copiedFrom a
    c.reg 19 = dst ∧ c.reg 20 = tx ∧ c.reg 21 = kp ∧ (c.reg 22).toNat = a.sp+896 ∧
    c.reg 23 = 33 ∧ (c.reg 29).toNat = a.sp+1136 := by
  have room := x.fits
  have low : (copiedFrom a).reg 19 = load (finished a) (a.sp+760) ∧
      (copiedFrom a).reg 20 = load (finished a) (a.sp+752) := by
    have sp : (staged (tested a)).sp = a.sp+560 := rfl
    unfold copiedFrom secondReturn restored frame
    dsimp only
    rw [sp,show a.sp+560+208-8 = a.sp+760 by omega,
      show a.sp+560+208-16 = a.sp+752 by omega]
    exact ⟨rfl,rfl⟩
  dsimp only
  refine ⟨?_,?_,?_,?_,x.length,?_⟩
  · rw [low.1,(done a).saved (by omega) (by omega),x.result]
  · rw [low.2,(done a).saved (by omega) (by omega),x.transaction]
  · change load (record a) (a.sp+520) = _
    rw [(recorded a).saved (by omega) (by omega),x.keyPtr]
  · change (load (record a) (a.sp+512)).toNat = _
    rw [(recorded a).saved (by omega) (by omega),x.copyPtr]
    exact GuardPowerBytes.repr (by omega)
  · change (load (finished a) (a.sp+768)).toNat = _
    rw [(done a).saved (by omega) (by omega),x.framePtr]
    exact GuardPowerBytes.repr (by omega)

theorem arguments (x : Input disk s cache a kp sigp tx dst k sig h) :
    CopyDigest.Before s cache (copiedFrom a) kp sigp k sig (HashWriter.mark h) := by
  obtain ⟨_,r20,_,r22,_⟩ := registers x
  have sp : (copiedFrom a).sp = a.sp+784 := rfl
  have mem : (copiedFrom a).mem = finished a := rfl
  have room := x.ranges.2.2.2.2.2.2.1
  have sigs := x.sigApart
  have keys := x.keyApart
  have sigAway := x.sigAway
  refine ⟨DeployAdmission.reframe x.frame rfl rfl, by omega, ?_, ?_, x.keyFits, ?_,
      ?_, ?_, ?_, ?_, by omega, ?_, ?_, ?_, ?_⟩
  · rw [r20]; exact x.sigFits
  · rw [r20]; omega
  · omega
  · rw [mem,r20,(done a).range (by omega) (by omega),x.sigDesc]
  · rw [mem,sp,(done a).range (by omega) (by omega),x.keyDesc]
  · rw [mem,(done a).range (by omega) (by omega),x.tagged]
  · rw [mem,(done a).range (by omega) (by omega),x.signature]
  · rw [mem,r22]
    exact (both x).2.2.2
  · rw [r20];omega
  · omega
  · omega

structure AtCopy (disk : Stack) (s cache : Nat) (a c : CPU)
    (kp sigp tx dst : UInt64) (k sig : Bytes) (h : Hash) : Prop where
  execution : run s a = some c
  image : Image disk c.mem (c.sp-528-1216) s
  ready : Ready disk c.mem s cache
  pc : c.pc = s+CopyDigest.entry
  stack : c.sp = a.sp+784
  stamp : c.mem (c.sp+160) = 0
  digest : get c.mem (c.sp+161) 32 = (HashWriter.mark h).toList
  args : CopyDigest.Before s cache c kp sigp k sig (HashWriter.mark h)
  slot : Slot s c
  regs : c.reg 19 = dst ∧ c.reg 20 = tx ∧ c.reg 21 = kp ∧ (c.reg 22).toNat = c.sp+112 ∧
    c.reg 23 = 33 ∧ (c.reg 29).toNat = c.sp+352
  outside : Unchanged a c.mem

theorem attached (ok : check disk = true) (x : Input disk s cache a kp sigp tx dst k sig h) :
    AtCopy disk s cache a (copiedFrom a) kp sigp tx dst k sig h := by
  have pre := (Caller.checked (fetched ok x.image).1).1
  have good := DeployAdmission.base (DeployAdmission.callerBase (CopyDigest.base pre))
  have sp : (copiedFrom a).sp = a.sp+784 := rfl
  have away := x.away
  have room := x.fits
  exact ⟨executed ok x,(done a).image x,
    DeployBind.moved good x.image.layout.page x.image.layout.fits x.ready ((done a).text x),
    (outerAddress x).2,sp,(both x).2.2.1,(both x).2.2.2,arguments x,
    ⟨by omega,by omega⟩,registers x,done a⟩

#print axioms registers
#print axioms arguments
#print axioms attached
end Fastpq.Security.DeployFlow.Digest
