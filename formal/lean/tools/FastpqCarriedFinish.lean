import FastpqCarriedFinishResult

/-! On an absent bundle, CMN wraps to zero and CSEL writes a null
bundle pointer. The primary signature always comes from the same
transaction at offset 456. Both pointers are stored before X27 is
restored from the caller's frame. -/
namespace Fastpq.Security.CarriedNative.Finish
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployFlow.Digest (load)
set_option maxRecDepth 21000
set_option maxHeartbeats 930000

def absent (a : CPU) := passed a (a.sp+560) 0xffffffffffffffff

theorem absent_mem (a : CPU) : (absent a).mem = record a (a.sp+560) 0 := by rfl

theorem posted (a : CPU) (alg : a.reg 19 = 0) (typeId : a.reg 25 = 2) :
    Returned a (restore (absent a)) := by
  have out (i : Nat) (sep : i < a.sp+560 ∨ a.sp+608 ≤ i) :
      (absent a).mem i = a.mem i := by
    rw [absent_mem]
    exact record_out _ _ _ _ (by omega)
  have saved (n : Nat) (hi : n ≤ 296) :
      load (absent a).mem (a.sp+n) = load a.mem (a.sp+n) := by
    unfold load
    suffices e : get (absent a).mem (a.sp+n) 8 = get a.mem (a.sp+n) 8 by rw [e]
    apply List.map_congr_left
    intro i h
    have := List.mem_range.mp h
    exact out _ (by omega)
  obtain ⟨head,len,byte,refs⟩ := recorded a (a.sp+560) 0
  rw [typeId] at head
  rw [alg] at byte
  refine ⟨rfl,congrArg UInt64.toNat (saved 296 (by decide)),
    saved 208 (by decide),saved 216 (by decide),saved 224 (by decide),saved 232 (by decide),
    saved 240 (by decide),saved 248 (by decide),saved 256 (by decide),saved 264 (by decide),
    saved 272 (by decide),saved 280 (by decide),saved 288 (by decide),saved 296 (by decide),
    ?_,?_,len,byte,?_,?_,out⟩
  · exact (AuthorityNative.Decode.read_pair head).1
  · exact (AuthorityNative.Decode.read_pair head).2
  · exact (AuthorityNative.Decode.read_pair refs).1
  · exact (AuthorityNative.Decode.read_pair refs).2

theorem returned {disk : Stack} {s h : Nat} {a : CPU}
    (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e24194) (fits : a.sp+800 < 2^64)
    (away : a.sp+800 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp)
    (txFits : (a.reg 27).toNat+472 ≤ 2^64)
    (dest : a.reg 24 = (a.sp+560).toUInt64)
    (alg : a.reg 19 = 0) (typeId : a.reg 25 = 2)
    (bundle : load a.mem ((a.reg 27).toNat+392) = 0xffffffffffffffff) :
    ∃ b, run s a = some b ∧ Returned a b := by
  have slot : (a.reg 27 + 392).toNat = (a.reg 27).toNat+392 := by
    rw [UInt64.toNat_add]
    change ((a.reg 27).toNat+392)%2^64 = _
    omega
  have rd : instructions a.mem s a.pc 12 = some body := by
    rw [pc];exact (fetched ok img).store
  have first : block s 12 a = some (absent a) := by
    rw [folded rd decoded.1,publish,slot,bundle,dest,GuardPowerBytes.repr (by omega)]
    rfl
  have same (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      (absent a).mem i = a.mem i := by
    rw [absent_mem]
    exact record_out _ _ _ _ (by omega)
  have img' : Image disk (absent a).mem h s :=
    ⟨img.accepted,img.layout,img.text.afterReturn same⟩
  have next : (absent a).pc = s+0x109e24174 := by
    change a.pc+44-76 = _
    omega
  have rd' : instructions (absent a).mem s (absent a).pc 8 = some tail := by
    rw [next];exact (fetched ok img').epilogue
  refine ⟨_,?_,posted a alg typeId⟩
  simp only [run,first,Option.bind_eq_bind,Option.bind_some,folded rd' decoded.2,closing]

#print axioms absent_mem
#print axioms posted
#print axioms returned
end Fastpq.Security.CarriedNative.Finish
