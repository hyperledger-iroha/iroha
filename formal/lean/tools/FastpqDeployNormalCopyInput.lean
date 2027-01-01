import FastpqDeployNormalCopyRun
import FastpqDeployNormalWrapperInput

/-! Transport the descriptor, signature and tagged-key bytes through
the normal transaction copy. The tag and digest premises concern the
returned object. Nothing is required of the previous destination. -/
namespace Fastpq.Security.DeployFlow.Normal.Copy
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open SourceAdmission (Hash)
open DeployConsumer (Image)
open DeployAdmission (Ready)
set_option maxRecDepth 18000
set_option maxHeartbeats 950000

def Clear (sp p n : Nat) : Prop :=
  (p+n ≤ sp+96 ∨ sp+119 ≤ p) ∧ (p+n ≤ sp+128 ∨ sp+151 ≤ p) ∧
  (p+n ≤ sp+360 ∨ sp+392 ≤ p)

structure Before (s cache : Nat) (a : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  frame : DeployNative.Frame (a.sp-64-528) s cache
    (set (set a.reg 1 sigp) 2 (a.sp+360).toUInt64)
  fp : (a.reg 29).toNat = a.sp+480
  stackFits : a.sp+496 < 2^64
  away : a.sp+496 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-64
  sigFits : (a.reg 21).toNat+456+16 ≤ 2^64
  descApart : (a.reg 21).toNat+456+16 ≤ a.sp-64-96 ∨ a.sp ≤ (a.reg 21).toNat+456
  sigApart : sigp.toNat+64 ≤ a.sp-64 ∨ a.sp ≤ sigp.toNat
  keyFits : kp.toNat+33 ≤ 2^64
  keyApart : kp.toNat+33 ≤ a.sp-64-528-2576 ∨ a.sp ≤ kp.toNat
  sigDesc : get a.mem ((a.reg 21).toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+80) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig
  x22 : (a.reg 22).toNat = a.sp+128
  x24 : (a.reg 24).toNat = a.sp+360
  tag : a.mem (a.sp+160) = 255
  digest : get a.mem (a.sp+161) 32 = msg.toList
  descClear : Clear a.sp ((a.reg 21).toNat+456) 16
  keyClear : Clear a.sp kp.toNat 33
  sigClear : Clear a.sp sigp.toNat 64

structure Copied (disk : Stack) (s cache : Nat) (a b : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  run : Copy.run s a = some b
  pos : b.pc = s+Normal.entry
  stack : b.sp = a.sp
  regs : ∀ i, i ≠ 8 → i ≠ 9 → b.reg i = a.reg i
  outside : ∀ i, Away a.sp i → b.mem i = a.mem i
  image : Image disk b.mem (b.sp-64-528-1216) s
  ready : Ready disk b.mem s cache
  before : Normal.Before s cache b kp sigp k sig msg

variable {disk : Stack} {a : CPU} {s cache : Nat} {kp sigp : UInt64}
    {k sig : Bytes} {msg : Hash}

theorem retained {p n : Nat} (safe : Clear a.sp p n) :
    get (output a).mem p n = get a.mem p n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  unfold Clear at safe
  exact outside a.mem a.sp _ (by unfold Away; omega)

theorem before (args : Before s cache a kp sigp k sig msg) :
    Normal.Before s cache (output a) kp sigp k sig msg := by
  refine ⟨DeployAdmission.reframe args.frame rfl rfl,args.fp,args.stackFits,args.away,args.sigFits,
    args.descApart,args.sigApart,args.keyFits,args.keyApart,?_,?_,?_,?_,?_⟩
  · exact (retained args.descClear).trans args.sigDesc
  · exact (retained (a:=a) (p:=a.sp+80) (n:=16) (by unfold Clear;omega)).trans args.keyDesc
  · exact (retained args.keyClear).trans args.tagged
  · exact (retained args.sigClear).trans args.signature
  · exact (copied a.mem a.sp).trans args.digest

theorem staged (ok : check disk = true) (img : Image disk a.mem (a.sp-64-528-1216) s)
    (ready : Ready disk a.mem s cache) (pos : a.pc = s+entry)
    (args : Before s cache a kp sigp k sig msg) :
    ∃ b, Copied disk s cache a b kp sigp k sig msg := by
  have align : a.sp%16 = 0 := by
    have := args.frame.aligned
    have := args.frame.deep
    omega
  have b : Bases a := ⟨args.x22,args.x24,args.fp,args.stackFits,align⟩
  have applied := run_eq ok img pos b
  rw [args.tag,DeployStrictExit.selected rfl] at applied
  have keep : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → (output a).mem i = a.mem i := by
    intro i lo hi
    have := args.away
    exact outside _ _ _ (by unfold Away;omega)
  have next : (output a).pc = s+Normal.entry := by
    change a.pc+232 = _
    rw [pos]
    unfold entry Normal.entry
    omega
  have good := DeployAdmission.base (Normal.base (base ok))
  exact ⟨output a,applied,next,rfl,regs a,outside a.mem a.sp,
    ⟨img.accepted,img.layout,img.text.afterReturn keep⟩,
    DeployBind.moved good img.layout.page img.layout.fits ready keep,before args⟩

#print axioms retained
#print axioms before
#print axioms staged
end Fastpq.Security.DeployFlow.Normal.Copy
