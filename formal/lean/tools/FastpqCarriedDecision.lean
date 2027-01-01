import FastpqCarriedDigest
import FastpqCarriedCompare

/-! Classify an arbitrary commitment reply by the actual branches.
Only replies with a clear tag bit reach the comparison. The compared
bytes exclude the tag and start at the next byte. -/
namespace Fastpq.Security.CarriedNative.Decision
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image)
set_option maxRecDepth 18000
set_option maxHeartbeats 700000

def Path (s : Nat) (a b : CPU) : Prop :=
  ∃ c, Digest.resume s a = some c ∧
    (if c.pc = s+0x109e23fd8 then Compare.run s c = some b else b = c)

def Matches (a : CPU) : Prop :=
  (a.mem (a.sp+104)).toNat%2 = 0 ∧
    get a.mem (a.sp+105) 50 = get a.mem ((a.reg 27).toNat+308) 50

structure Returned (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  regs : ∀ j, 19 ≤ j → j ≤ 29 → b.reg j = a.reg j
  choice : (Matches a ∧ b.pc = s+0x109e24194) ∨ (¬Matches a ∧ b.pc = s+0x109e2402c)

variable {disk : Stack} {s h : Nat} {a b c : CPU}

theorem deterministic (p : Path s a b) (q : Path s a c) : b = c := by
  obtain ⟨x,first,left⟩ := p
  obtain ⟨y,second,right⟩ := q
  have eq : x = y := Option.some.inj (first.symm.trans second)
  subst y
  split at left <;> rename_i cond <;> simp only [cond,↓reduceIte] at right
  · exact Option.some.inj (left.symm.trans right)
  · exact left.trans right.symm

theorem decided (dg : Digest.check disk = true) (cmp : Compare.check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x109e23f80)
    (fits : a.sp+800 < 2^64) (txFits : (a.reg 27).toNat+472 ≤ 2^64) :
    ∃ b, Path s a b ∧ Returned s a b := by
  obtain ⟨c,resume,d⟩ := Digest.returned dg img pc fits
  rcases d.choice with ⟨even,next⟩ | ⟨odd,stop⟩
  · have tx : c.reg 27 = a.reg 27 := d.regs 27 (by decide) (by decide)
    obtain ⟨b,go,r⟩ := Compare.executed cmp (by rw [d.mem];exact img) next
      (by rw [d.sp];exact fits) (by rw [tx];exact txFits)
    refine ⟨b,⟨c,resume,?_⟩,r.sp.trans d.sp,r.mem.trans d.mem,?_,?_⟩
    · simp only [next,↓reduceIte,go]
    · exact fun j lo hi => (r.regs j lo hi).trans (d.regs j lo hi)
    · have result := r.choice
      rw [d.mem,d.sp,tx] at result
      rcases result with ⟨eq,hit⟩ | ⟨ne,miss⟩
      · exact Or.inl ⟨⟨even,eq⟩,hit⟩
      · exact Or.inr ⟨fun m => ne m.2,miss⟩
  · have skip : c.pc ≠ s+0x109e23fd8 := by omega
    refine ⟨c,⟨c,resume,?_⟩,d.sp,d.mem,d.regs,Or.inr ⟨fun m => odd m.1,stop⟩⟩
    simp only [skip,↓reduceIte]

theorem onPath (dg : Digest.check disk = true) (cmp : Compare.check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x109e23f80)
    (fits : a.sp+800 < 2^64) (txFits : (a.reg 27).toNat+472 ≤ 2^64)
    (path : Path s a b) : Returned s a b := by
  obtain ⟨c,q,r⟩ := decided dg cmp img pc fits txFits
  rw [deterministic path q]
  exact r

theorem Returned.accepted (r : Returned s a b) : b.pc = s+0x109e24194 ↔ Matches a := by
  rcases r.choice with ⟨ok,pc⟩ | ⟨fail,pc⟩
  · exact iff_of_true pc ok
  · exact iff_of_false (by omega) fail

theorem Returned.rejected (r : Returned s a b) : b.pc = s+0x109e2402c ↔ ¬Matches a := by
  rcases r.choice with ⟨ok,pc⟩ | ⟨fail,pc⟩
  · exact iff_of_false (by omega) (fun no => no ok)
  · exact iff_of_true pc fail

#print axioms deterministic
#print axioms decided
#print axioms onPath
#print axioms Returned.accepted
#print axioms Returned.rejected
end Fastpq.Security.CarriedNative.Decision
