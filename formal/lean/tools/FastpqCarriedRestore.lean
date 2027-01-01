import FastpqCarriedLayout
import FastpqCarriedEntry
import FastpqCarriedFinish

/-! Recover the witness from the terminal descriptor and the twelve
saved registers. The intervening calls preserve the named bytes and
registers. The original caller's stack position is given separately
because the entry receipt records only the new SP. -/
namespace Fastpq.Security.CarriedNative.Restore
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open AuthorityNative.Prefix (Borrow)
set_option maxRecDepth 20000
set_option maxHeartbeats 1200000

variable {s f : Nat} {sigp tx wp : UInt64} {k : Bytes} {a b c d : CPU}

private theorem restored (call : Entry.Called s (f+256) a b)
    (sp : c.sp = b.sp)
    (save : ∀ i, f+464 ≤ i → i < f+560 → c.mem i = b.mem i)
    (r : Finish.Returned c d) :
    ∀ i, 19 ≤ i → i ≤ 30 → d.reg i = a.reg i := by
  have saved (n : Nat) (lo : 208 ≤ n) (hi : n ≤ 296) :
      load c.mem (c.sp+n) = load b.mem (f+256+n) := by
    rw [sp,call.sp]
    unfold load
    rw [PayloadNative.read (m:=b.mem) (t:=c.mem) (p:=f+256+n) (n:=8)
      (fun i l h => save i (by omega) (by omega))]
  intro i lo hi
  have cases : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨ i = 25 ∨
      i = 26 ∨ i = 27 ∨ i = 28 ∨ i = 29 ∨ i = 30 := by omega
  rcases cases with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl
  · exact r.x19.trans ((saved 280 (by decide) (by decide)).trans call.saved19)
  · exact r.x20.trans ((saved 272 (by decide) (by decide)).trans call.saved20)
  · exact r.x21.trans ((saved 264 (by decide) (by decide)).trans call.saved21)
  · exact r.x22.trans ((saved 256 (by decide) (by decide)).trans call.saved22)
  · exact r.x23.trans ((saved 248 (by decide) (by decide)).trans call.saved23)
  · exact r.x24.trans ((saved 240 (by decide) (by decide)).trans call.saved24)
  · exact r.x25.trans ((saved 232 (by decide) (by decide)).trans call.saved25)
  · exact r.x26.trans ((saved 224 (by decide) (by decide)).trans call.saved26)
  · exact r.x27.trans ((saved 216 (by decide) (by decide)).trans call.saved27)
  · exact r.x28.trans ((saved 208 (by decide) (by decide)).trans call.saved28)
  · exact r.x29.trans ((saved 288 (by decide) (by decide)).trans call.saved29)
  · exact r.lr.trans ((saved 296 (by decide) (by decide)).trans call.saved30)

theorem witnessed (fits : f+1056 < 2^64)
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (desc : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456)
    (sig : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat)
    (stack : a.sp = f+560) (arg : a.reg 0 = tx) (dst : a.reg 8 = (f+816).toUInt64)
    (layout : Layout f a.mem tx wp k) (call : Entry.Called s (f+256) a b)
    (sp : c.sp = b.sp) (regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i)
    (save : ∀ i, f+464 ≤ i → i < f+560 → c.mem i = b.mem i)
    (keep : Borrow s f sigp tx b.mem c.mem)
    (key : ∀ i, wp.toNat ≤ i → i < wp.toNat+32 → c.mem i = b.mem i)
    (r : Finish.Returned c d) :
    AuthorityNative.Witness s f sigp tx a d wp k ∧
    load d.mem (f+848) = tx + 456 ∧ load d.mem (f+856) = 0 := by
  have pos := sp.trans call.sp
  have before (i : Nat) (gap : i < f ∨ f+1056 ≤ i) : b.mem i = a.mem i :=
    call.outside i (by omega)
  have after (i : Nat) (gap : i < f ∨ f+1056 ≤ i) : d.mem i = c.mem i :=
    r.outside i (by omega)
  have stable := ((Borrow.of_outside away desc sig before).trans keep).trans
    (Borrow.of_outside away desc sig after)
  have addr : (a.reg 8).toNat = f+816 := by rw [dst,GuardPowerBytes.repr (by omega)]
  have back := restored call sp save r
  have entry : d.pc = (a.reg 30).toNat := by rw [r.pc,← r.lr,back 30 (by decide) (by decide)]
  have ret : AuthorityNative.Return s f sigp tx a d :=
    ⟨entry,by rw [r.sp,pos,stack],fun i lo hi => back i lo (by omega),stable⟩
  have ptr : c.reg 21 = wp := by
    rw [regs 21 (by decide) (by decide),call.x21,call.x1,arg,layout.ptr]
  have len : c.reg 22 = 32 := by
    rw [regs 22 (by decide) (by decide),call.x22,call.x2,arg,layout.len]
  have bytes : get d.mem wp.toNat 32 = k := by
    have apart := layout.outside
    refine Eq.trans (PayloadNative.read (m:=a.mem) ?_) layout.bytes
    intro i lo hi
    exact (after i (by omega)).trans ((key i lo hi).trans (before i (by omega)))
  have src := (regs 27 (by decide) (by decide)).trans (call.x27.trans arg)
  refine ⟨⟨ret,?_,?_,?_,?_,layout.fit,layout.outside,bytes⟩,?_,?_⟩
  · rw [addr,← show c.sp+560 = f+816 by omega];exact r.tag
  · rw [addr,← show c.sp+568 = f+816+8 by omega];exact r.ptr.trans ptr
  · rw [addr,← show c.sp+576 = f+816+16 by omega];exact r.len.trans len
  · rw [addr,← show c.sp+584 = f+816+24 by omega];exact r.alg
  · rw [← show c.sp+592 = f+848 by omega,r.primary,src]
  · rw [← show c.sp+600 = f+856 by omega];exact r.bundle

#print axioms witnessed
end Fastpq.Security.CarriedNative.Restore
