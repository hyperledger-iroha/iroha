import FastpqDeployNormalHashInput

/-! The normal transaction returns its marked object at P+160.
Observe all six saved words in the memory *after* the 33-byte write,
then supply the normal copy's inputs, including the newly marked hash. -/
namespace Fastpq.Security.DeployFlow.Normal.HashReturn
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open Digest (load)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

def memory (a : CPU) : Stack :=
  Digest.inner a.mem (a.sp+208) (a.sp+223) (a.sp+720) 255

def output (a : CPU) : CPU := Digest.back a (memory a)

structure Returned (disk : Stack) (s cache : Nat) (a b : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (h : Hash) : Prop where
  run : Digest.block s 13 a = some b
  pos : b.pc = s+Copy.entry
  stack : b.sp = a.sp+560
  outside : ∀ i, i < a.sp+720 ∨ a.sp+753 ≤ i → b.mem i = a.mem i
  image : Image disk b.mem (b.sp-64-528-1216) s
  ready : Ready disk b.mem s cache
  before : Copy.Before s cache b kp sigp k sig (HashWriter.mark h)
  x19 : b.reg 19 = load a.mem (a.sp+536)
  x20 : b.reg 20 = load a.mem (a.sp+528)
  x23 : b.reg 23 = a.reg 23

variable {disk : Stack} {a : CPU} {s cache : Nat} {kp sigp tx : UInt64}
    {k sig : Bytes} {h : Hash}

theorem outside (a : CPU) (i : Nat) (sep : i < a.sp+720 ∨ a.sp+753 ≤ i) :
    memory a i = a.mem i := Digest.inner_out i sep

theorem kept {p n : Nat} (sep : p+n ≤ a.sp+720 ∨ a.sp+753 ≤ p) :
    get (memory a) p n = get a.mem p n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact outside a _ (by omega)

private theorem saved (a : CPU) (p : Nat) (endp : p+8 ≤ a.sp+720) :
    load (memory a) p = load a.mem p := by
  unfold load
  rw [kept (Or.inl endp)]

theorem fetched (ok : check disk = true) (x : Input disk s cache a kp sigp tx k sig h) :
    Digest.block s 13 a = some (output a) := by
  have words := (Digest.fetched (base ok).1 x.image).2.1
  have recEq : Digest.rawStore a = memory a := by
    rw [Digest.rawStore,x.base,x.scratch,x.tag]
    rfl
  rw [Digest.initial (by rw [x.pc]; exact words),recEq]
  rfl

theorem restored (x : Input disk s cache a kp sigp tx k sig h) :
    let b := output a
    b.pc = s+Copy.entry ∧ b.sp = a.sp+560 ∧
    b.reg 19 = load a.mem (a.sp+536) ∧ b.reg 20 = load a.mem (a.sp+528) ∧
    b.reg 21 = tx ∧ (b.reg 22).toNat = a.sp+688 ∧ b.reg 23 = a.reg 23 ∧
    (b.reg 24).toNat = a.sp+920 ∧ (b.reg 29).toNat = a.sp+1040 ∧
    b.reg 30 = (s+Copy.entry).toUInt64 := by
  have cap : s+0x118d08000 ≤ 2^64 := x.image.layout.fits
  have fit := x.fits
  have p19 : (output a).reg 19 = load (memory a) (a.sp+536) := by
    dsimp only [output,Digest.back,Digest.frame]
    rw [show a.sp+544-8 = a.sp+536 by omega]
    rfl
  have p20 : (output a).reg 20 = load (memory a) (a.sp+528) := by
    dsimp only [output,Digest.back,Digest.frame]
    rw [show a.sp+544-16 = a.sp+528 by omega]
    rfl
  have lr : load (memory a) (a.sp+552) = (s+Copy.entry).toUInt64 :=
    (saved a _ (by omega)).trans x.lr
  refine ⟨?_,rfl,p19.trans (saved a _ (by omega)),p20.trans (saved a _ (by omega)),
    (saved a (a.sp+520) (by omega)).trans x.transaction,?_,rfl,x.x24,?_,lr⟩
  · change (load (memory a) (a.sp+552)).toNat = _
    rw [lr,GuardPowerBytes.repr (by unfold Copy.entry;omega)]
  · change (load (memory a) (a.sp+512)).toNat = _
    rw [saved a _ (by omega),x.x22,GuardPowerBytes.repr (by omega)]
  · change (load (memory a) (a.sp+544)).toNat = _
    rw [saved a _ (by omega),x.fp,GuardPowerBytes.repr (by omega)]

theorem before (x : Input disk s cache a kp sigp tx k sig h) :
    Copy.Before s cache (output a) kp sigp k sig (HashWriter.mark h) := by
  obtain ⟨_,sp,_,_,r21,r22,_,r24,fp,_⟩ := restored x
  have mem : (output a).mem = memory a := rfl
  have da := x.descApart
  have ka := x.keyApart
  have sa := x.sigApart
  have xa := x.away
  refine ⟨DeployAdmission.reframe x.frame rfl rfl,fp,x.fits,by omega,?_,?_,by omega,
    x.keyFits,by omega,?_,?_,?_,?_,r22,r24,Digest.inner_tag,?_,?_,?_,?_⟩
  · rw [r21];exact x.sigFits
  · rw [r21];omega
  · rw [mem,r21,kept (by omega),x.sigDesc]
  · rw [mem,sp,kept (by omega)]
    exact x.keyDesc
  · rw [mem,kept (by omega),x.tagged]
  · rw [mem,kept (by omega),x.signature]
  · exact Digest.marked (p:=a.sp+208) (d:=a.sp+720) (tag:=255) (by omega) x.raw
  · rw [r21];unfold Copy.Clear;omega
  · unfold Copy.Clear;omega
  · unfold Copy.Clear;omega

theorem staged (ok : check disk = true) (x : Input disk s cache a kp sigp tx k sig h) :
    ∃ b, Returned disk s cache a b kp sigp k sig h := by
  have same : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → memory a i = a.mem i := by
    intro i lo hi
    have := x.away
    exact outside a _ (by omega)
  have good := DeployAdmission.base (Normal.base (Copy.base (base ok).2))
  obtain ⟨pc,sp,r19,r20,_,_,r23,_⟩ := restored x
  exact ⟨output a,fetched ok x,pc,sp,outside a,
    ⟨x.image.accepted,x.image.layout,x.image.text.afterReturn same⟩,
    DeployBind.moved good x.image.layout.page x.image.layout.fits x.ready same,
    before x,r19,r20,r23⟩

#print axioms outside
#print axioms kept
#print axioms fetched
#print axioms restored
#print axioms before
#print axioms staged
end Fastpq.Security.DeployFlow.Normal.HashReturn
