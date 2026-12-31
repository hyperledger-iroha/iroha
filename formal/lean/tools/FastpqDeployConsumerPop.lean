import FastpqDeployConsumerEntry

/-! Pop the 224-byte inlined constructor frame and branch on its
full X0 result. The two post-indexed loads use the current memory.
The unconditional branch skips the arithmetic subroutines. -/
namespace Fastpq.Security.DeployConsumerPop
open DeployConsumer (words pc Image)
open GuardSave (CPU Bank set)
open WideStack (Stack)
open DeployFile (fetch)
open ReturnSave (load)
set_option maxRecDepth 24000
set_option maxHeartbeats 560000

inductive Op where
  | release (n : Nat)
  | pair (x y n : Nat)
  | jump (imm : Nat)
  | nonzero (imm : Nat)
  deriving DecidableEq, Repr

/-- Only SP-based ADD and post-indexed LDP with positive writeback
occur here. The conditional branch has the 64-bit register form. -/
def decode (w : Nat) : Option Op :=
  let x := w%32
  let y := w/1024%32
  let imm := w/32768%128
  if w/2^22 = 0x91000000/2^22 ∧ w%1024 = 1023 then
    some (.release (w/1024%4096))
  else if w/2^22 = 0xa8c00000/2^22 ∧ w/32%32 = 31 ∧ 0 < imm ∧ imm < 64 ∧
      x ≠ y ∧ x < 31 ∧ y < 31 then
    some (.pair x y (8*imm))
  else if w/2^26 = 5 then some (.jump (w%2^26))
  else if w/2^24 = 0xb5 ∧ x = 0 then some (.nonzero (w/32%2^19))
  else none

def step (a : CPU) : Op → CPU
  | .release n => {a with sp := a.sp+n, pc := a.pc+4}
  | .pair x y n =>
    let row := load a.mem a.sp
    {a with sp := a.sp+n, pc := a.pc+4, reg := set (set a.reg x row.1) y row.2}
  | .jump imm => {a with pc := GuardControl.target a.pc imm}
  | .nonzero imm =>
    let target := if imm < 2^18 then a.pc+4*imm else a.pc+4*imm-2^21
    {a with pc := if a.reg 0 = 0 then a.pc+4 else target}

def next (slide : Nat) (a : CPU) : Option CPU :=
  ((fetch a.mem slide a.pc).bind decode).map (step a)

def run (slide : Nat) (a : CPU) : Option CPU :=
  let n := next slide
  ((((n a).bind n).bind n).bind n).bind n

variable {disk : Stack} {sp slide base : Nat} {a : CPU} {r : Bank}

def restored (u r : Bank) :=
  set (set (set (set u 21 (r 21)) 30 (r 30)) 19 (r 19)) 20 (r 20)

theorem fetched
    (f : ∀ i, (343 ≤ i ∧ i ≤ 346) ∨ i = 533 →
      fetch a.mem slide (pc slide i) = some words[i]!)
    (pos : a.pc = pc slide 343) (stk : a.sp = base-224) (low : 224 ≤ base)
    (first : load a.mem (base-32) = (r 21,r 30))
    (second : load a.mem (base-16) = (r 19,r 20)) :
    run slide a = some ⟨base,pc slide (if a.reg 0 = 0 then 534 else 571),
      restored a.reg r,a.mem⟩ := by
  let b : CPU := ⟨base-32,pc slide 344,a.reg,a.mem⟩
  let c : CPU := ⟨base-16,pc slide 345,set (set a.reg 21 (r 21)) 30 (r 30),a.mem⟩
  let d : CPU := ⟨base,pc slide 346,restored a.reg r,a.mem⟩
  let e : CPU := ⟨base,pc slide 533,restored a.reg r,a.mem⟩
  have add : next slide a = some b := by
    rw [next,pos,f 343 (by decide)]
    change some (α:=CPU) ⟨a.sp+192,a.pc+4,a.reg,a.mem⟩ = _
    rw [show a.sp+192 = base-32 by omega,pos]
    rfl
  have one : next slide b = some c := by
    have word : fetch b.mem slide b.pc = some 0xa8c17bf5 := f 344 (by decide)
    rw [next,word]
    change some (step b (.pair 21 30 16)) = _
    simp only [step,b,first,show base-32+16 = base-16 by omega]
    rfl
  have two : next slide c = some d := by
    have word : fetch c.mem slide c.pc = some 0xa8c153f3 := f 345 (by decide)
    rw [next,word]
    change some (step c (.pair 19 20 16)) = _
    simp only [step,c,second,show base-16+16 = base by omega]
    rfl
  have jump : next slide d = some e := by
    have word : fetch d.mem slide d.pc = some 0x140000bb := f 346 (by decide)
    rw [next,word]
    rfl
  have word : fetch e.mem slide e.pc = some 0xb50004c0 := f 533 (.inr rfl)
  rw [run,add,Option.bind_some,one,Option.bind_some,two,Option.bind_some,jump,
    Option.bind_some,next,word]
  change some (step e (.nonzero 38)) = _
  change some (α:=CPU) ⟨base,if a.reg 0 = 0 then pc slide 534 else pc slide 571,
    restored a.reg r,a.mem⟩ = _
  split <;> rfl

theorem executed (h : Image disk a.mem sp slide)
    (pos : a.pc = pc slide 343) (stk : a.sp = base-224) (low : 224 ≤ base)
    (first : load a.mem (base-32) = (r 21,r 30))
    (second : load a.mem (base-16) = (r 19,r 20)) :
    ∃ b, run slide a = some b ∧ b.sp = base ∧
      b.pc = pc slide (if a.reg 0 = 0 then 534 else 571) ∧ b.mem = a.mem ∧
      b.reg 19 = r 19 ∧ b.reg 20 = r 20 ∧ b.reg 21 = r 21 ∧ b.reg 30 = r 30 ∧
      ∀ i, i ≠ 19 → i ≠ 20 → i ≠ 21 → i ≠ 30 → b.reg i = a.reg i := by
  have e := fetched (fun i hi => h.word i (by omega)) pos stk low first second
  refine ⟨_,e,rfl,rfl,rfl,rfl,rfl,rfl,rfl,?_⟩
  intro i a19 a20 a21 a30
  simp only [restored,GuardSave.set,a19,a20,a21,a30,↓reduceIte]

#print axioms fetched
#print axioms executed
end Fastpq.Security.DeployConsumerPop
