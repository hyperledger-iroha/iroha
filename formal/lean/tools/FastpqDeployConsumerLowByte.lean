import FastpqDeployConsumerReturn

/-! The fixed-array verifier returns in W0. The adapter loads 255 into
W8 and tests W8 AND NOT W0 with BICS. WZR discards the result and the
next branch reads only the zero flag. -/
namespace Fastpq.Security.DeployConsumerLowByte
open GuardSave (CPU set)
open WideStack (Stack)
open DeployConsumer (Image pc simple branchEq)
open DeployFile (fetch)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000

def bics (slide : Nat) (a : CPU) : Option (CPU × Bool) :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0x6a20011f then
      let value := (a.reg 8).toUInt32 &&& ~~~(a.reg 0).toUInt32
      some ({a with pc := a.pc+4},decide (value = 0))
    else none

def run (slide : Nat) (a : CPU) : Option CPU :=
  ((simple slide a).bind (bics slide)).bind (branchEq slide)

theorem lowByte (x : UInt64) :
    ((255 : UInt32) &&& ~~~x.toUInt32) = 0 ↔ x.toNat%256 = 255 := by
  rw [← UInt32.toNat_inj,UInt32.toNat_and,Nat.and_comm,
      show (255 : UInt32).toNat = 2^8-1 from rfl,Nat.and_two_pow_sub_one_eq_mod,
      UInt32.toNat_not,UInt64.toNat_toUInt32]
  change (4294967295 - x.toNat%4294967296)%256 = 0 ↔ _
  omega

variable {disk : Stack} {a : CPU} {sp slide : Nat}

theorem executed (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 568) :
    ∃ b, run slide a = some b ∧
      b.pc = pc slide (if (a.reg 0).toNat%256 = 255 then 586 else 571) ∧
      b.mem = a.mem ∧ b.sp = a.sp ∧ ∀ i, i ≠ 8 → b.reg i = a.reg i := by
  let t := {a with pc := pc slide 569,reg := set a.reg 8 255}
  let u := {t with pc := pc slide 570}
  have mov : simple slide a = some t := by
    have first : fetch a.mem slide a.pc = some 0x52801fe8 := by
      rw [pos]; exact h.word 568 (by decide)
    rw [simple,DeployPhysicalExit.step,first]
    change some (α:=CPU) {a with pc := a.pc+4,reg := set a.reg 8 255} = _
    rw [pos]; rfl
  have flags : bics slide t = some (u,decide ((a.reg 0).toNat%256 = 255)) := by
    have second : fetch t.mem slide t.pc = some 0x6a20011f := h.word 569 (by decide)
    rw [bics,second]
    change some (u,decide (((255 : UInt32) &&& ~~~(a.reg 0).toUInt32) = 0)) = _
    simp only [lowByte]
  refine ⟨{u with pc := pc slide (if (a.reg 0).toNat%256 = 255 then 586 else 571)},
    ?_,rfl,rfl,rfl,?_⟩
  · have third : fetch u.mem slide u.pc = some 0x54000200 := h.word 570 (by decide)
    rw [run,mov,Option.bind_some,flags,Option.bind_some,branchEq,third]
    by_cases hz : (a.reg 0).toNat%256 = 255 <;> simp only [hz,↓reduceIte,decide_true,
      decide_false] <;> rfl
  · intro i hi
    exact DeployPhysical.otherwise hi

#print axioms lowByte
#print axioms executed
end Fastpq.Security.DeployConsumerLowByte
