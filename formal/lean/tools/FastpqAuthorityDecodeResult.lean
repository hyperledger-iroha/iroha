import FastpqAuthorityDecodeCall

/-! CBZ observes W0, including when the upper half of X0 is nonzero.
The success stores write the pointer and length first and the tag last.
The nonzero branch ends here at the first rejection instruction. -/
namespace Fastpq.Security.AuthorityNative.Decode
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployFlow.Digest (load)
open DeployConsumer (Image)
open DeployFile (instructions)
open DecoderRefinement (writeLE)
set_option maxRecDepth 21000
set_option maxHeartbeats 930000

structure Returned (a b : CPU) : Prop where
  sp : b.sp = a.sp+96
  pc : b.pc = (load a.mem (a.sp+88)).toNat
  x24 : b.reg 24 = load a.mem (a.sp+32)
  x23 : b.reg 23 = load a.mem (a.sp+40)
  x22 : b.reg 22 = load a.mem (a.sp+48)
  x21 : b.reg 21 = load a.mem (a.sp+56)
  x20 : b.reg 20 = load a.mem (a.sp+64)
  x19 : b.reg 19 = load a.mem (a.sp+72)
  x29 : b.reg 29 = load a.mem (a.sp+80)
  lr : b.reg 30 = load a.mem (a.sp+88)
  tag : load b.mem (a.sp+256) = 0xffffffffffffffff
  ptr : load b.mem (a.sp+264) = a.reg 21
  len : load b.mem (a.sp+272) = a.reg 24
  outside : ∀ i, i < a.sp+256 ∨ a.sp+280 ≤ i → b.mem i = a.mem i

def record (a : CPU) : Stack :=
  let m := ReturnSave.store a.mem (a.sp+264) (a.reg 21,a.reg 24)
  put m (a.sp+256) (writeLE 8 0xffffffffffffffff)

theorem record_out (a : CPU) (i : Nat) (sep : i < a.sp+256 ∨ a.sp+280 ≤ i) :
    record a i = a.mem i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [record,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

private theorem recorded (a : CPU) :
    load (record a) (a.sp+256) = 0xffffffffffffffff ∧
    ReturnSave.load (record a) (a.sp+264) = (a.reg 21,a.reg 24) := by
  constructor
  · rw [record,load,AffineFrame.read _ _ _ _ (CompactFields.width ..)]
    rfl
  · have same (p : Nat) (hi : a.sp+264 ≤ p) :
        ChallengeStack.word (record a) p =
          ChallengeStack.word (ReturnSave.store a.mem (a.sp+264) (a.reg 21,a.reg 24)) p := by
      rw [record,ChallengeStack.word,AffineFrame.apart _ _ _ _ _
        (by rw [CompactFields.width];omega)]
      rfl
    rw [ReturnSave.load,same _ (by omega),same _ (by omega)]
    exact ReturnSave.stored _ _ _

def restore (b : CPU) : CPU :=
  let p := b.sp
  let m := b.mem
  let r := set (set b.reg 29 (load m (p+80))) 30 (load m (p+88))
  let r := set (set r 20 (load m (p+64))) 19 (load m (p+72))
  let r := set (set r 22 (load m (p+48))) 21 (load m (p+56))
  let r := set (set r 24 (load m (p+32))) 23 (load m (p+40))
  ⟨p+96,(load m (p+88)).toNat,r,m⟩

def passed (s : Nat) (a : CPU) : CPU :=
  ⟨a.sp,s+0x109e311e0,set a.reg 8 0xffffffffffffffff,record a⟩

theorem posted (s : Nat) (a : CPU) : Returned a (restore (passed s a)) := by
  have saved (n : Nat) (hi : n ≤ 88) :
      load (record a) (a.sp+n) = load a.mem (a.sp+n) := by
    unfold load
    suffices e : get (record a) (a.sp+n) 8 = get a.mem (a.sp+n) 8 by rw [e]
    apply List.map_congr_left
    intro i h
    have := List.mem_range.mp h
    exact record_out _ _ (by omega)
  obtain ⟨tag,pair⟩ := recorded a
  exact ⟨rfl,congrArg UInt64.toNat (saved 88 (by decide)),
    saved 32 (by decide),saved 40 (by decide),saved 48 (by decide),saved 56 (by decide),
    saved 64 (by decide),saved 72 (by decide),saved 80 (by decide),saved 88 (by decide),
    tag,(read_pair pair).1,(read_pair pair).2,record_out a⟩

theorem closing (a : CPU) : close.foldl step a = restore a := by rfl

theorem publish (s : Nat) (a : CPU) (dst : (a.reg 19).toNat = a.sp+256) :
    success.foldl step {a with pc := s+0x109e311f8} = passed s a := by
  change CPU.mk a.sp (s+0x109e311f8+12-36) (set a.reg 8 0xffffffffffffffff)
    (put (ReturnSave.store a.mem ((a.reg 19).toNat+8) (a.reg 21,a.reg 24))
      (a.reg 19).toNat (writeLE 8 0xffffffffffffffff)) = _
  rw [dst,show s+0x109e311f8+12-36 = s+0x109e311e0 by omega]
  rfl

#print axioms record_out
#print axioms posted
#print axioms closing
#print axioms publish
end Fastpq.Security.AuthorityNative.Decode
