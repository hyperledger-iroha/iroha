import FastpqDeployNormalPlaceInput
import FastpqDeployNormalHashReturn

/-! The restored frame at the copy entry can also be placed with any
supplied digest. This second existence statement concerns the copy
entry alone. The path through the finalizer produces a marked digest. -/
namespace Fastpq.Security.DeployFlow.Normal.Copy
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployService (Locations)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
set_option maxHeartbeats 950000
set_option maxRecDepth 26000

structure Layout (s : Nat) (m : Stack) (a : CPU) (kp : UInt64) : Prop where
  x20 : a.reg 20 = kp
  x23 : a.reg 23 = 33
  slots : Place.Slots s m a.mem a.sp (a.reg 19) (a.reg 21)

variable {disk m : Stack} {a : CPU} {s cache : Nat} {kp sigp tx : UInt64}
  {k sig : Bytes} {h : Hash}

theorem fromInput (x : HashReturn.Input disk s cache a kp sigp tx k sig h)
    (l : HashReturn.Layout s m a kp tx) : Layout s m (HashReturn.output a) kp := by
  obtain ⟨_,sp,x19,x20,x21,_,x23,_⟩ := HashReturn.restored x
  refine ⟨x20.trans l.x20,x23.trans l.x23,?_⟩
  rw [sp,x19,x21]
  exact l.slots.kept (HashReturn.outside a)

def supply (b : CPU) (msg : Hash) : CPU :=
  {b with mem := put b.mem (b.sp+161) msg.toList}

private theorem supplied (ok : check disk = true)
    (x : HashReturn.Input disk s cache a kp sigp tx k sig h)
    (l : HashReturn.Layout s m a kp tx) (msg : Hash) :
    let b := supply (HashReturn.output a) msg
    Image disk b.mem (b.sp-64-528-1216) s ∧ Ready disk b.mem s cache ∧
    b.pc = s+entry ∧ Before s cache b kp sigp k sig msg ∧ Layout s m b kp := by
  let r := HashReturn.output a
  let b := supply r msg
  have prev := HashReturn.before x
  have lay := fromInput x l
  obtain ⟨pos,sp,_,_,x21,_⟩ := HashReturn.restored x
  have stk : r.sp = a.sp+560 := sp
  have txreg : r.reg 21 = tx := x21
  have width : msg.toList.length = 32 := by simp
  have keep (i : Nat) (sep : i < r.sp+160 ∨ r.sp+193 ≤ i) :
      b.mem i = r.mem i := WideStack.outside _ _ _ _ (by rw [width];omega)
  have same (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      b.mem i = a.mem i := by
    have := x.away
    exact (keep _ (by omega)).trans (HashReturn.outside a _ (by omega))
  have read (p n : Nat) (sep : p+n ≤ r.sp+160 ∨ r.sp+193 ≤ p) :
      get b.mem p n = get r.mem p n := by
    apply List.map_congr_left
    intro i hi
    exact keep _ (by have := List.mem_range.mp hi;omega)
  have good := DeployAdmission.base (Normal.base (base ok))
  refine ⟨⟨x.image.accepted,x.image.layout,x.image.text.afterReturn same⟩,
    DeployBind.moved good x.image.layout.page x.image.layout.fits x.ready same,pos,
    ⟨prev.frame,prev.fp,prev.stackFits,prev.away,prev.sigFits,prev.descApart,
      prev.sigApart,prev.keyFits,prev.keyApart,?_,?_,?_,?_,prev.x22,prev.x24,?_,
      AffineFrame.read _ _ _ _ width,prev.descClear,prev.keyClear,prev.sigClear⟩,
    lay.x20,lay.x23,lay.slots.kept keep⟩
  · exact (read ((r.reg 21).toNat+456) 16 (by rw [txreg];have := x.descApart;omega)).trans
      prev.sigDesc
  · exact (read (r.sp+80) 16 (by omega)).trans prev.keyDesc
  · exact (read kp.toNat 33 (by have := x.keyApart;omega)).trans prev.tagged
  · exact (read sigp.toNat 64 (by have := x.sigApart;omega)).trans prev.signature
  · exact (WideStack.outside r.mem (r.sp+161) msg.toList (r.sp+160) (by omega)).trans prev.tag

theorem placed (ok : check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (msg : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Image disk a.mem (a.sp-64-528-1216) s ∧ Ready disk a.mem s cache ∧
      a.pc = s+entry ∧ Before s cache a kp sigp k sig msg ∧ Layout s m a kp := by
  obtain ⟨p,m,t,go,r⟩ := Place.available ok l initial fallback kw sw msg
  obtain ⟨x,lay⟩ := HashReturn.fromRows r
  exact ⟨m,supply (HashReturn.output (HashReturn.arrange p s t)) msg,
    (p+496).toUInt64,(p+544).toUInt64,go,supplied ok x lay msg⟩

#print axioms fromInput
#print axioms placed
end Fastpq.Security.DeployFlow.Normal.Copy
