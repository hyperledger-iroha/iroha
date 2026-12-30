import FastpqDeployConsumerImage

/-! Word 13 calls backwards. Use its sign-extended displacement and the
saved link, then model CMN X0,#1 and the EQ branch at the actual return PC.
The validator receives the caller's SP, registers and memory. -/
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

open DeployWords (validateEntry)
open DeployDalekTotal (status)
open DeployMapped (Argument)
open DeployValidatorStatus (Returned)

def link (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w/2^26 = 37 then
      some {a with pc := GuardControl.target a.pc w, reg := set a.reg 30 (a.pc+4).toUInt64}
    else none

def invoke (slide : Nat) (v w : Volatile) (a : CPU) :=
  (link slide a).bind fun t =>
    if t.pc = slide+validateEntry ∧ 1216 ≤ t.sp then
      DeployPhysicalLinked.run v w t.mem (t.sp-1216) slide t.reg
    else none

def compare (slide : Nat) (a : CPU) :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0xb100041f then some ({a with pc := a.pc+4},a.reg 0+1 == 0)
    else none

def branchEq (slide : Nat) (t : CPU × Bool) :=
  (fetch t.1.mem slide t.1.pc).bind fun w =>
    if w/2^24 = 0x54 ∧ w%32 = 0 ∧ w/32%2^19 < 2^18 then
      some {t.1 with pc := t.1.pc + (if t.2 then 4*(w/32%2^19) else 4)}
    else none

def test (slide : Nat) (a : CPU) := (compare slide a).bind (branchEq slide)

theorem destination (slide : Nat) :
    GuardControl.target (pc slide 13) words[13]! = slide+validateEntry := by
  rw [show pc slide 13 = slide+(entry+4*13) by unfold pc;omega,
      GuardControl.shifted slide _ _ (by decide)]
  rfl

theorem linked (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 13) :
    link slide a = some {a with pc := slide+validateEntry, reg := set a.reg 30 (pc slide 14).toUInt64} := by
  rw [link,pos,h.word _ (by decide),Option.bind_some,
    selected (show words[13]!/2^26 = 37 by decide),destination]
  rfl

theorem invoked (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 13)
    (stk : a.sp = sp+1216) (arg : Argument k a.mem sp a.reg) (v w : Volatile) :
    ∃ b, invoke slide v w a = some b ∧ b.pc = pc slide 14 ∧ b.sp = sp+1216 ∧
      b.reg 0 = status k ∧ (∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i) ∧
      (∀ i, i < sp-1360 ∨ sp+1216 ≤ i → b.mem i = a.mem i) ∧
      Image disk b.mem sp slide := by
  let r := set a.reg 30 (pc slide 14).toUInt64
  have input : Argument k a.mem sp r := ⟨arg.fits,arg.apart,arg.value⟩
  have ok : pc slide 14 < 2^64 := by
    have := h.layout.fits
    unfold pc entry;omega
  obtain ⟨b,e,out,_,ready,_⟩ := DeployPhysicalLinked.decision h.base input v w
  refine ⟨b,?_,out.ret.trans (GuardPowerBytes.repr ok),out.stack,out.value,?_,
    fun i hi => out.outside i (by omega),h.accepted,h.layout,ready.imageBytes⟩
  · rw [invoke,linked h pos,Option.bind_some]
    simp only [stk,show 1216 ≤ sp+1216 by omega,Nat.add_sub_cancel,↓reduceIte,true_and]
    exact e
  · intro i lo hi
    rw [out.restored _ lo (by omega)]
    simp only [r,GuardSave.set,show i ≠ 30 by omega,↓reduceIte]

theorem tested (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 14) :
    test slide a = some {a with pc := pc slide (if GuardDecision.proceeds (a.reg 0) then 18 else 16)} := by
  have step : compare slide a = some ({a with pc := pc slide 15},GuardDecision.proceeds (a.reg 0)) := by
    rw [compare,pos,h.word _ (by decide)]
    rfl
  rw [test,step,Option.bind_some,branchEq]
  have branch := h.word 15 (by decide)
  change fetch _ _ _ = some 0x54000060 at branch
  simp only [branch,Option.bind_some]
  cases GuardDecision.proceeds (a.reg 0) <;> rfl

#print axioms destination
#print axioms linked
#print axioms invoked
#print axioms tested
end Fastpq.Security.DeployConsumer
