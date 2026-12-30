import FastpqDeployConsumerStores

/-! Both early exits write the tag before the common register restores.
The words in the payload are observed machine values, even when the
source-level variant leaves part of that storage unspecified. -/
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

open DeployConsumerFrame (leave Intact)

def mark (slide : Nat) (a : CPU) :=
  (simple slide a).bind fun t =>
    if t.pc = pc slide 17 then simple slide t else some t

def reject (slide : Nat) (a : CPU) :=
  ((mark slide a).bind (stores slide)).bind (leave slide)

theorem tagged (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 574) :
    mark slide a = some {a with pc := pc slide 575,reg := set a.reg 8 10} := by
  have rd : fetch a.mem slide a.pc = some 0x52800148 := by
    rw [pos];exact h.word 574 (by decide)
  let t := {a with pc := pc slide 575,reg := set a.reg 8 10}
  have step : simple slide a = some t := by
    rw [simple,DeployPhysicalExit.step,rd]
    change some (α:=CPU) {a with pc := a.pc+4,reg := set a.reg 8 10} = _
    rw [pos];rfl
  have ne : t.pc ≠ pc slide 17 := by change pc slide 575 ≠ _;unfold pc;omega
  rw [mark,step,Option.bind_some,otherwise ne]

theorem jumped (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 16) :
    mark slide a = some {a with pc := pc slide 575,reg := set a.reg 8 5} := by
  let t := {a with pc := pc slide 17,reg := set a.reg 8 5}
  have step : simple slide a = some t := by
    have rd : fetch a.mem slide a.pc = some 0x528000a8 := by
      rw [pos];exact h.word 16 (by decide)
    rw [simple,DeployPhysicalExit.step,rd]
    change some (α:=CPU) {a with pc := a.pc+4,reg := set a.reg 8 5} = _
    rw [pos];rfl
  have rd : fetch t.mem slide t.pc = some 0x1400022e := h.word 17 (by decide)
  rw [mark,step,Option.bind_some,selected (show t.pc = pc slide 17 from rfl),
    simple,DeployPhysicalExit.step,rd]
  rfl

theorem marked (h : Image disk a.mem sp slide) {short : Bool}
    (pos : a.pc = pc slide (if short then 16 else 574)) :
    mark slide a = some {a with pc := pc slide 575,reg := set a.reg 8 (if short then 5 else 10)} := by
  cases short with
  | false => exact tagged h pos
  | true => exact jumped h pos

structure Rejected (m : Stack) (sp : Nat) (r : Bank) (b : CPU) (tag code : UInt64) : Prop where
  stack : b.sp = sp+1696
  link : b.pc = (r 30).toNat
  regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = r i
  fields : Fields b.mem (r 8).toNat tag code
  outside : ∀ i, (i < sp-1360 ∨ sp+1696 ≤ i) → (i < (r 8).toNat ∨ (r 8).toNat+24 ≤ i) →
    b.mem i = m i

theorem rejected (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (saved : Saved m sp r a) {short : Bool} (pos : a.pc = pc slide (if short then 16 else 574)) :
    ∃ b, reject slide a = some b ∧ Rejected m sp r b (if short then 5 else 10) (a.reg 0) ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  let tag : UInt64 := if short then 5 else 10
  let u := {a with pc := pc slide 575,reg := set a.reg 8 tag}
  let t := {a with
    pc := pc slide 578
    reg := set u.reg 8 32
    mem := record a.mem (r 8).toNat tag (a.reg 0)}
  have img := h.kept saved.outside
  have updated : Image disk t.mem sp slide :=
    img.update input.separate (untouched _ _ _ _)
  have ptr : u.reg 19 = r 8 := saved.result
  have stop : stores slide u = some t := by
    rw [stored (a:=u) img rfl (by rw [ptr];exact input.separate),ptr]
    rfl
  have intact : Intact m (sp+1216) r t.mem := by
    intro i lo hi
    exact (untouched _ _ _ _ i (by have := input.apart;omega)).trans (saved.intact i lo hi)
  obtain ⟨b,e,stk,link,mem,_,regs⟩ := DeployConsumerFrame.left
    (a:=t) rfl saved.stack (updated.block 578 8 (by decide)) intact
  have out (i : Nat) (lo : i < sp-1360 ∨ sp+1696 ≤ i)
      (hi : i < (r 8).toNat ∨ (r 8).toNat+24 ≤ i) : b.mem i = m i := by
    rw [mem];exact (untouched _ _ _ _ i hi).trans (saved.outside i lo)
  refine ⟨b,?_,⟨stk,link,regs,?_,out⟩,input.kept out,?_⟩
  · rw [reject,marked img pos,Option.bind_some,show stores slide {a with
      pc := pc slide 575,reg := set a.reg 8 (if short then 5 else 10)} = some t from stop,
      Option.bind_some,e]
  · rw [mem];exact written _ _ _ _
  · rw [mem];exact updated

#print axioms tagged
#print axioms jumped
#print axioms marked
#print axioms rejected
end Fastpq.Security.DeployConsumer
