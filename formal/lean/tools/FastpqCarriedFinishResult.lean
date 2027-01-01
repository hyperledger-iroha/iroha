import FastpqCarriedFinishCode

/-! The halfword and byte stores retain arbitrary bits from X26 and X20.
The algorithm occupies just the first byte of the halfword. No condition
on either neighbouring byte is needed to recover that algorithm. -/
namespace Fastpq.Security.CarriedNative.Finish
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxRecDepth 21000
set_option maxHeartbeats 1050000

structure Returned (a b : CPU) : Prop where
  sp : b.sp = a.sp+304
  pc : b.pc = (load a.mem (a.sp+296)).toNat
  x28 : b.reg 28 = load a.mem (a.sp+208)
  x27 : b.reg 27 = load a.mem (a.sp+216)
  x26 : b.reg 26 = load a.mem (a.sp+224)
  x25 : b.reg 25 = load a.mem (a.sp+232)
  x24 : b.reg 24 = load a.mem (a.sp+240)
  x23 : b.reg 23 = load a.mem (a.sp+248)
  x22 : b.reg 22 = load a.mem (a.sp+256)
  x21 : b.reg 21 = load a.mem (a.sp+264)
  x20 : b.reg 20 = load a.mem (a.sp+272)
  x19 : b.reg 19 = load a.mem (a.sp+280)
  x29 : b.reg 29 = load a.mem (a.sp+288)
  lr : b.reg 30 = load a.mem (a.sp+296)
  tag : load b.mem (a.sp+560) = 2
  ptr : load b.mem (a.sp+568) = a.reg 21
  len : load b.mem (a.sp+576) = a.reg 22
  alg : b.mem (a.sp+584) = 0
  primary : load b.mem (a.sp+592) = a.reg 27 + 456
  bundle : load b.mem (a.sp+600) = 0
  outside : ∀ i, i < a.sp+560 ∨ a.sp+608 ≤ i → b.mem i = a.mem i

/-- The first argument of STP at the end of the stores is always
the primary signature address. The second depends on the bundle tag. -/
def record (a : CPU) (d : Nat) (q : UInt64) : Stack :=
  let m := ReturnSave.store a.mem d (a.reg 25,a.reg 21)
  let m := put m (d+16) (writeLE 8 (a.reg 22).toNat)
  let m := put m (d+24) (writeLE 2 (insert (a.reg 19) (a.reg 26)).toNat)
  let m := put m (d+26) (writeLE 1 (a.reg 20).toNat)
  ReturnSave.store m (d+32) (a.reg 27 + 456,q)

theorem record_out (a : CPU) (d : Nat) (q : UInt64) (i : Nat)
    (sep : i < d ∨ (d+27 ≤ i ∧ i < d+32) ∨ d+48 ≤ i) :
    record a d q i = a.mem i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [record,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem low (x y : UInt64) : (insert x y).toNat.toUInt8 = x.toNat.toUInt8 := by
  apply UInt8.toNat_inj.mp
  rw [insert,GuardPowerBytes.repr (by omega)]
  change (x.toNat%256 + (y.toNat%2^24)*256)%256 = x.toNat%256
  omega

private theorem word (m : Stack) (d : Nat) (x : UInt64) :
    load (put m d (writeLE 8 x.toNat)) d = x := by
  rw [load,AffineFrame.read _ _ _ _ (CompactFields.width ..),
    CompactFields.little_write 8 _ x.toNat_lt]
  simp

theorem recorded (a : CPU) (d : Nat) (q : UInt64) :
    ReturnSave.load (record a d q) d = (a.reg 25,a.reg 21) ∧
    load (record a d q) (d+16) = a.reg 22 ∧
    record a d q (d+24) = (a.reg 19).toNat.toUInt8 ∧
    ReturnSave.load (record a d q) (d+32) = (a.reg 27 + 456,q) := by
  refine ⟨?_,?_,?_,ReturnSave.stored ..⟩
  · rw [record,ReturnSave.disjoint _ _ _ _ (by omega)]
    have skip (m : Stack) (p : Nat) (bs : List UInt8) (h : d+16 ≤ p) :
        ReturnSave.load (put m p bs) d = ReturnSave.load m d := by
      simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,AffineFrame.apart]
    rw [skip _ _ _ (by omega),skip _ _ _ (by omega),skip _ _ _ (by omega)]
    exact ReturnSave.stored ..
  · have skip (m : Stack) (p : Nat) (bs : List UInt8) (h : d+24 ≤ p) :
        load (put m p bs) (d+16) = load m (d+16) := by
      rw [load,AffineFrame.apart _ _ _ _ _ (by omega)]
      rfl
    simp (disch := omega) only [record,ReturnSave.store,ChallengeStack.pair,skip,word]
  · simp (disch := simp only [CompactFields.width];omega) only
      [record,ReturnSave.store,ChallengeStack.pair,WideStack.outside]
    rw [put]
    simp only [Nat.le_refl,↓reduceIte,Nat.sub_self]
    exact low _ _

def restore (b : CPU) : CPU :=
  let p := b.sp
  let m := b.mem
  let r := set (set b.reg 29 (load m (p+288))) 30 (load m (p+296))
  let r := set (set r 20 (load m (p+272))) 19 (load m (p+280))
  let r := set (set r 22 (load m (p+256))) 21 (load m (p+264))
  let r := set (set r 24 (load m (p+240))) 23 (load m (p+248))
  let r := set (set r 26 (load m (p+224))) 25 (load m (p+232))
  let r := set (set r 28 (load m (p+208))) 27 (load m (p+216))
  ⟨p+304,(load m (p+296)).toNat,r,m⟩

def chosen (tx v : UInt64) : UInt64 := if decide (v+1 = 0) then 0 else tx+392

def ready (a : CPU) (v : UInt64) : Local :=
  let r := set (set a.reg 8 (a.reg 27 + 392)) 9 v
  let q := chosen (a.reg 27) v
  let r := set (set r 8 q) 9 (a.reg 27 + 456)
  let r := set r 19 (insert (a.reg 19) (a.reg 26))
  ⟨⟨a.sp,a.pc+24,r,a.mem⟩,decide (v+1 = 0)⟩

def passed (a : CPU) (d : Nat) (v : UInt64) : CPU :=
  ⟨a.sp,a.pc+44-76,(ready a v).cpu.reg,record a d (chosen (a.reg 27) v)⟩

theorem closing (a : CPU) : execute close a = restore a := by rfl

private def fetchOps : List Op := [.add 8 27 392,.ldr 9 27 392]
private def selectOps : List Op :=
  [.cmn 9 1,.zeroEq 8 8,.add 9 27 456,.bfi8 19 26]
private def stores : List Op :=
  [.stp 25 21 24 0,.str 8 22 24 16,.str 2 19 24 24,.str 1 20 24 26,
    .stp 9 8 24 32,.back 76]

private def loaded (a : CPU) (v : UInt64) : Local :=
  ⟨⟨a.sp,a.pc+8,set (set a.reg 8 (a.reg 27 + 392)) 9 v,a.mem⟩, false⟩

private theorem reading (a : CPU) :
    fetchOps.foldl step ⟨a,false⟩ = loaded a (load a.mem (a.reg 27 + 392).toNat) := by
  rfl

private theorem selecting (a : CPU) (v : UInt64) :
    selectOps.foldl step (loaded a v) = ready a v := by
  rfl

private theorem store (a : CPU) (v : UInt64) :
    (stores.foldl step (ready a v)).cpu = passed a (a.reg 24).toNat v := by
  rfl

theorem publish (a : CPU) : execute success a =
    passed a (a.reg 24).toNat (load a.mem (a.reg 27 + 392).toNat) := by
  rw [execute,show success = (fetchOps ++ selectOps) ++ stores by rfl,
    List.foldl_append,List.foldl_append,reading,selecting,store]

#print axioms record_out
#print axioms low
#print axioms recorded
#print axioms closing
#print axioms publish
end Fastpq.Security.CarriedNative.Finish
