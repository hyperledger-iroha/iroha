import FastpqDeployConsumerLowByte
import FastpqDeployConsumerFailure
import FastpqDeployConsumerSuccess
import FastpqBorrowedCall

/-! The deployed caller has a one-word success tag, unlike the
two tags of the separately linked borrowed-key caller. Relate the
decisions, preserving each caller's result encoding. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open DeployConsumerFrame (Intact)

def complete (slide : Nat) (a : CPU) :=
  (DeployConsumerLowByte.run slide a).bind fun t =>
    if t.pc = pc slide 586 then DeployConsumerSuccess.run slide t
    else DeployConsumerFailure.run slide t

def accepts (m : Stack) (r : Bank) :=
  get m (r 8).toNat 8 = writeLE 8 0xffffffffffffffff

structure Completed (sp : Nat) (r : Bank) (a b : CPU) : Prop where
  stack : b.sp = sp+1696
  link : b.pc = (r 30).toNat
  registers : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = r i
  accepted : accepts b.mem r ↔ (a.reg 0).toNat % 256 = 255
  agrees : accepts b.mem r ↔ BorrowedCall.success (BorrowedCall.consume (a.reg 0).toNat) = true
  tail : accepts b.mem r →
    get b.mem ((r 8).toNat+8) 16 = get a.mem ((r 8).toNat+8) 16
  failure : ¬ accepts b.mem r → Fields b.mem (r 8).toNat 10 (a.reg 26)

theorem different (no : Fields m (r 8).toNat 10 (a.reg 26)) : ¬ accepts m r := by
  unfold accepts
  rw [no.first]
  decide

theorem completed (h : Image disk a.mem sp slide) (input : Args k sig msg a.mem sp slide r)
    (pos : a.pc = pc slide 568) (stack : a.sp = sp+1216) (ptr : a.reg 19 = r 8)
    (intact : Intact m (sp+1216) r a.mem) :
    ∃ b, complete slide a = some b ∧ Completed sp r a b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  obtain ⟨c,step,pcEq,mem,stk,keep⟩ := DeployConsumerLowByte.executed h pos
  have h' : Image disk c.mem sp slide := by rw [mem];exact h
  have arg : Args k sig msg c.mem sp slide r := by rw [mem];exact input
  have save : Intact m (sp+1216) r c.mem := by rw [mem];exact intact
  have addr := (keep 19 (by decide)).trans ptr
  rw [complete,step,Option.bind_some]
  by_cases yes : (a.reg 0).toNat%256 = 255
  · rw [selected yes] at pcEq
    obtain ⟨b,e,t,rest⟩ := DeployConsumerSuccess.executed h' arg pcEq (stk.trans stack) addr save
    have ok : accepts b.mem r := t.value
    rw [selected pcEq]
    refine ⟨b,e,⟨t.stack,t.link,t.regs,⟨fun _ => yes,fun _ => ok⟩,?_,?_,
      fun no => (no ok).elim⟩,rest⟩
    · rw [BorrowedCall.lowByte,decide_eq_true_eq]
      exact ⟨fun _ => yes,fun _ => ok⟩
    · intro _
      rw [← mem];exact t.tail
  · rw [otherwise yes] at pcEq
    have skip : c.pc ≠ pc slide 586 := by rw [pcEq];unfold pc;omega
    rw [otherwise skip]
    obtain ⟨b,e,t,rest⟩ := DeployConsumerFailure.executed h' arg pcEq (stk.trans stack) addr save
    have no := different (a:=c) (r:=r) t.fields
    refine ⟨b,e,⟨t.stack,t.link,t.regs,iff_of_false no yes,?_,fun ok => (no ok).elim,?_⟩,rest⟩
    · rw [BorrowedCall.lowByte,decide_eq_true_eq]
      exact iff_of_false no yes
    · intro _
      rw [← keep 26 (by decide)];exact t.fields

#print axioms different
#print axioms completed
end Fastpq.Security.DeployConsumer
