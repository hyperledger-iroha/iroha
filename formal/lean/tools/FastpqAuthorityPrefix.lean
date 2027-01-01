import FastpqAuthorityEntry

/-! Compose the ordinary prologue with its first return and stop on
entry to the witness helper. The fee response is supplied explicitly.
Only its returned byte, frame and borrowed ranges are needed here. -/
namespace Fastpq.Security.AuthorityNative.Prefix
open GuardSave (CPU)
open WideStack (Stack)
open DeployConsumer (Image)
set_option maxRecDepth 20000
set_option maxHeartbeats 600000

structure Borrow (s f : Nat) (sigp tx : UInt64) (m t : Stack) : Prop where
  code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i
  descriptor : ∀ i, tx.toNat+456 ≤ i → i < tx.toNat+456+16 → t i = m i
  signature : ∀ i, sigp.toNat ≤ i → i < sigp.toNat+64 → t i = m i

variable {disk m t u : Stack} {s h f : Nat} {a b : CPU} {sigp tx : UInt64}

theorem Borrow.trans (left : Borrow s f sigp tx m t)
    (right : Borrow s f sigp tx t u) : Borrow s f sigp tx m u :=
  ⟨fun i lo hi => (right.code i lo hi).trans (left.code i lo hi),
    fun i lo hi => (right.descriptor i lo hi).trans (left.descriptor i lo hi),
    fun i lo hi => (right.signature i lo hi).trans (left.signature i lo hi)⟩

theorem Borrow.of_outside
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (descApart : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456)
    (sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat)
    (outside : ∀ i, i < f ∨ f+1056 ≤ i → t i = m i) : Borrow s f sigp tx m t :=
  ⟨fun i lo hi => outside i (by omega), fun i lo hi => outside i (by omega),
    fun i lo hi => outside i (by omega)⟩

theorem Borrow.image (keep : Borrow s f sigp tx m t) (img : Image disk m h s) :
    Image disk t h s := PayloadNative.image img keep.code

structure Fee (s f : Nat) (sigp tx : UInt64) (b c : CPU) : Prop where
  pc : c.pc = (b.reg 30).toNat
  sp : c.sp = b.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i
  keep : Borrow s f sigp tx b.mem c.mem
  tag : c.mem (b.reg 8).toNat = 255

def Path (s f : Nat) (sigp tx : UInt64) (a d : CPU) : Prop :=
  ∃ b c, Entry.run s a = some b ∧ Entry.Called s (f+560) a b ∧
    Fee s f sigp tx b c ∧ Entry.resume s c = some d ∧ Entry.Bound s c d

structure Called (s f : Nat) (sigp tx : UInt64) (a d : CPU) : Prop where
  keep : Borrow s f sigp tx a.mem d.mem
  sp : d.sp = f+560
  pc : d.pc = s+0x109e23e50
  x0 : d.reg 0 = tx
  x8 : d.reg 8 = (f+816).toUInt64
  x21 : d.reg 21 = tx
  x22 : d.reg 22 = (f+688).toUInt64
  fp : d.reg 29 = (f+1040).toUInt64
  lr : d.reg 30 = (s+0x105bc3c24).toUInt64

theorem proceed (ok : Entry.check disk = true) (img : Image disk a.mem h s)
    (txReg : a.reg 1 = tx)
    (fits : f+1056 < 2^64)
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (descApart : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456)
    (sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat)
    {c : CPU} (first : Entry.Called s (f+560) a b) (reply : Fee s f sigp tx b c) :
    ∃ d, Entry.resume s c = some d ∧ Entry.Bound s c d ∧ Called s f sigp tx a d := by
  have save : Borrow s f sigp tx a.mem b.mem :=
    Borrow.of_outside away descApart sigApart fun i h => first.outside i (by omega)
  have kept := save.trans reply.keep
  have ret : c.pc = s+0x105bc3b70 := by
    have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
    rw [reply.pc,first.lr,GuardPowerBytes.repr (by omega)]
  have frame := reply.sp.trans first.sp
  have fp := (reply.regs 29 (by decide) (by decide)).trans first.fp
  have tag : c.mem (c.sp+160) = 255 := by rw [frame,← first.slot];exact reply.tag
  obtain ⟨d,resume,bound⟩ := Entry.next ok (kept.image img) ret (by omega)
    (by rw [frame];exact fp) tag
  have tx21 := (reply.regs 21 (by decide) (by decide)).trans (first.x21.trans txReg)
  refine ⟨d,resume,bound,?_,bound.sp.trans frame,bound.pc,
    bound.x0.trans tx21,?_,(bound.regs 21 (by decide) (by decide)).trans tx21,
    ?_,(bound.regs 29 (by decide) (by decide)).trans fp,bound.lr⟩
  · rw [bound.mem]
    exact kept
  · rw [bound.x8,frame]
  · exact (bound.regs 22 (by decide) (by decide)).trans
      ((reply.regs 22 (by decide) (by decide)).trans first.x22)

theorem invoked (ok : Entry.check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3b3c) (sp : a.sp = f+1056) (txReg : a.reg 1 = tx)
    (fits : f+1056 < 2^64)
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (descApart : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456)
    (sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat)
    (fee : ∀ b, Entry.Called s (f+560) a b → ∃ c, Fee s f sigp tx b c) :
    ∃ d, Path s f sigp tx a d ∧ Called s f sigp tx a d := by
  obtain ⟨b,start,first⟩ := Entry.invoked (p:=f+560) ok img pc sp fits
  obtain ⟨c,reply⟩ := fee b first
  obtain ⟨d,go,bound,out⟩ := proceed ok img txReg fits away descApart sigApart first reply
  exact ⟨d,⟨b,c,start,first,reply,go,bound⟩,out⟩

#print axioms proceed
#print axioms Borrow.trans
#print axioms Borrow.of_outside
#print axioms Borrow.image
#print axioms invoked
end Fastpq.Security.AuthorityNative.Prefix
