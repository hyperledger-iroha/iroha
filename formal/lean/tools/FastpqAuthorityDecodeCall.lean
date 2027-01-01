import FastpqAuthorityDecodeCode

/-! The helper entry reserves 96 bytes and retains its incoming
indirect result pointer in X19. The constructor's own return slot
starts at SP+8, just below the first saved pair. -/
namespace Fastpq.Security.AuthorityNative.Decode
open GuardSave (CPU Bank set)
open WideStack (Stack)
open DeployFlow.Digest (load)
open DeployConsumer (Image)
open DeployFile (instructions)
open ReturnSave (store)
set_option maxRecDepth 18000
set_option maxHeartbeats 820000

structure Called (s p : Nat) (a b : CPU) : Prop where
  sp : b.sp = p
  pc : b.pc = s+0x107d8d0c8
  x0 : b.reg 0 = a.reg 0
  x1 : b.reg 1 = a.reg 1
  x2 : b.reg 2 = a.reg 2
  x8 : b.reg 8 = (p+8).toUInt64
  x19 : b.reg 19 = a.reg 8
  x20 : b.reg 20 = a.reg 0
  x22 : b.reg 22 = a.reg 2
  x23 : b.reg 23 = a.reg 1
  fp : b.reg 29 = (p+80).toUInt64
  lr : b.reg 30 = (s+0x109e31108).toUInt64
  saved24 : load b.mem (p+32) = a.reg 24
  saved23 : load b.mem (p+40) = a.reg 23
  saved22 : load b.mem (p+48) = a.reg 22
  saved21 : load b.mem (p+56) = a.reg 21
  saved20 : load b.mem (p+64) = a.reg 20
  saved19 : load b.mem (p+72) = a.reg 19
  saved29 : load b.mem (p+80) = a.reg 29
  saved30 : load b.mem (p+88) = a.reg 30
  outside : ∀ i, i < p+32 ∨ p+96 ≤ i → b.mem i = a.mem i

def save (a : CPU) (p : Nat) :=
  let r := a.reg
  let m := store a.mem (p+32) (r 24,r 23)
  let m := store m (p+48) (r 22,r 21)
  let m := store m (p+64) (r 20,r 19)
  store m (p+80) (r 29,r 30)

def callee (a : CPU) (p : Nat) : CPU :=
  let r := set a.reg 29 (p+80).toUInt64
  let r := set (set r 22 (a.reg 2)) 23 (a.reg 1)
  let r := set (set r 20 (a.reg 0)) 19 (a.reg 8)
  let r := set (set r 8 (p+8).toUInt64) 30 (a.pc+48).toUInt64
  ⟨p,a.pc+44-0x20a403c,r,save a p⟩

private theorem opening (a : CPU) :
    start.foldl step a = callee a (a.sp-96) := by rfl

private theorem retained (a : CPU) (p : Nat) :
    ReturnSave.load (save a p) (p+32) = (a.reg 24,a.reg 23) ∧
    ReturnSave.load (save a p) (p+48) = (a.reg 22,a.reg 21) ∧
    ReturnSave.load (save a p) (p+64) = (a.reg 20,a.reg 19) ∧
    ReturnSave.load (save a p) (p+80) = (a.reg 29,a.reg 30) := by
  simp (disch := omega) only [save,ReturnSave.disjoint,ReturnSave.stored,and_self]

theorem save_out (a : CPU) (p i : Nat) (apart : i < p+32 ∨ p+96 ≤ i) :
    save a p i = a.mem i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,store,ChallengeStack.pair,WideStack.outside]

theorem read_pair {t : Stack} {p : Nat} {x y : UInt64}
    (eq : ReturnSave.load t p = (x,y)) : load t p = x ∧ load t (p+8) = y :=
  ⟨congrArg Prod.fst eq,congrArg Prod.snd eq⟩

theorem invoked {disk : Stack} {s h p : Nat} {a : CPU}
    (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e310d8) (stack : a.sp = p+96) (fits : p+592 < 2^64) :
    ∃ b, run s a = some b ∧ Called s p a b := by
  have rd : instructions a.mem s a.pc 12 = some entry := by
    rw [pc];exact (fetched ok img).prologue
  have slot : ((callee a p).reg 8).toNat = p+8 := GuardPowerBytes.repr (by omega)
  obtain ⟨u,v,w,z⟩ := retained a p
  refine ⟨callee a p,?_,rfl,?_,rfl,rfl,rfl,?_,rfl,rfl,rfl,rfl,rfl,?_,
    (read_pair u).1,(read_pair u).2,(read_pair v).1,(read_pair v).2,
    (read_pair w).1,(read_pair w).2,(read_pair z).1,(read_pair z).2,save_out a p⟩
  · rw [run,folded rd decoded.1,opening,show a.sp-96 = p by omega]
  · change a.pc+44-0x20a403c = _
    omega
  · exact UInt64.toNat_inj.mp (slot.trans (GuardPowerBytes.repr (by omega)).symm)
  · change (a.pc+48).toUInt64 = _
    rw [pc]

#print axioms save_out
#print axioms read_pair
#print axioms invoked
end Fastpq.Security.AuthorityNative.Decode
