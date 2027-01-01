import FastpqAuthorityAuth
import FastpqAuthorityDecode

/-! From the ordinary bound-witness response to the raw-key parser.
The response supplies the single-key variant, byte span and algorithm.
No parser outcome is required. -/
namespace Fastpq.Security.AuthorityNative.Bridge
open GuardSave (CPU)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 740000
set_option maxRecDepth 12000

structure Input (s f : Nat) (a : CPU) (wp tx : UInt64) : Prop where
  sp : a.sp = f+560
  pc : a.pc = s+0x105bc3c24
  x21 : a.reg 21 = tx
  x22 : a.reg 22 = (f+688).toUInt64
  fp : a.reg 29 = (f+1040).toUInt64
  tag : load a.mem (f+816) = 2
  ptr : load a.mem (f+824) = wp
  len : load a.mem (f+832) = 32
  alg : a.mem (f+840) = 0

def Path (s f : Nat) (a b : CPU) : Prop :=
  ∃ c, Auth.run s a = some c ∧ Auth.Called s a c ∧
    Decode.run s c = some b ∧ Decode.Called s (f+464) c b

structure Called (s f : Nat) (a b : CPU) (wp tx : UInt64) : Prop where
  sp : b.sp = f+464
  pc : b.pc = s+0x107d8d0c8
  x0 : b.reg 0 = 0
  x1 : b.reg 1 = wp
  x2 : b.reg 2 = 32
  x8 : b.reg 8 = (f+472).toUInt64
  x19 : b.reg 19 = (f+720).toUInt64
  x20 : b.reg 20 = 0
  x22 : b.reg 22 = 32
  x23 : b.reg 23 = wp
  lr : b.reg 30 = (s+0x109e31108).toUInt64
  saved24 : load b.mem (f+496) = (f+920).toUInt64
  saved22 : load b.mem (f+512) = (f+688).toUInt64
  saved21 : load b.mem (f+520) = tx
  saved29 : load b.mem (f+544) = (f+1040).toUInt64
  saved30 : load b.mem (f+552) = (s+0x105bc3d20).toUInt64
  outside : ∀ i, i < f ∨ f+1056 ≤ i → b.mem i = a.mem i

theorem invoked {disk : Stack} {s h f : Nat} {a : CPU} {wp tx : UInt64}
    (ok : Auth.check disk = true) (dec : Decode.check disk = true) (img : Image disk a.mem h s)
    (fits : f+1056 < 2^64)
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (input : Input s f a wp tx) : ∃ b, Path s f a b ∧ Called s f a b wp tx := by
  have sp := input.sp
  obtain ⟨c,first,x⟩ := Auth.invoked ok img input.pc (by omega) (by omega)
    (by rw [sp];exact input.fp) (by rw [sp];exact input.x22) (by rw [sp];exact input.tag)
  have image : Image disk c.mem h s :=
    PayloadNative.image img (fun i lo hi => x.outside i (by omega))
  obtain ⟨b,last,y⟩ := Decode.invoked (p:=f+464) dec image x.pc
    (by rw [x.sp,sp]) (by omega)
  have alg : c.reg 0 = 0 := by rw [x.x0,sp,show f+560+280 = f+840 by omega,input.alg];rfl
  have ptr : c.reg 1 = wp := by rw [x.x1,sp];exact input.ptr
  have len : c.reg 2 = 32 := by rw [x.x2,sp];exact input.len
  refine ⟨b,⟨c,first,x,last,y⟩,y.sp,y.pc,y.x0.trans alg,y.x1.trans ptr,y.x2.trans len,y.x8,
    y.x19.trans (by rw [x.x8,sp]),y.x20.trans alg,y.x22.trans len,y.x23.trans ptr,y.lr,
    y.saved24.trans (by rw [x.x24,sp]),?_,?_,?_,y.saved30.trans x.lr,?_⟩
  · exact y.saved22.trans ((x.regs 22 (by decide) (by decide) (by decide) (by decide)).trans input.x22)
  · exact y.saved21.trans ((x.regs 21 (by decide) (by decide) (by decide) (by decide)).trans input.x21)
  · exact y.saved29.trans ((x.regs 29 (by decide) (by decide) (by decide) (by decide)).trans input.fp)
  · intro i sep
    exact (y.outside i (by omega)).trans (x.outside i (by omega))

#print axioms invoked
end Fastpq.Security.AuthorityNative.Bridge
