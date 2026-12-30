import FastpqDeployConsumerReturn

/-! The late failure path writes tag 10 and the saved value in X26
through X19. The branch at word 573 skips the identity path's MOV.
The epilogue then restores the caller's X26 from the saved strip. -/
namespace Fastpq.Security.DeployConsumerFailure
open GuardSave (CPU Bank set)
open WideStack (Stack)
open DeployFile (fetch)
open NoritoProof (Bytes)
open DeployConsumer (Image Args Rejected pc simple stores stored record untouched written)
open DeployConsumerFrame (Intact leave)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m disk : Stack} {sp slide : Nat} {r : Bank} {a : CPU} {k sig msg : Bytes}

def move (slide : Nat) (a : CPU) :=
  ((fetch a.mem slide a.pc).bind GuardSave.decode).map (GuardSave.step a)

def mark (slide : Nat) (a : CPU) :=
  ((simple slide a).bind (move slide)).bind (simple slide)

def run (slide : Nat) (a : CPU) :=
  ((mark slide a).bind (stores slide)).bind (leave slide)

theorem marked (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 571) :
    mark slide a = some {a with
      pc := pc slide 575
      reg := set (set a.reg 8 10) 0 (a.reg 26)} := by
  let v := {a with pc := pc slide 572,reg := set a.reg 8 10}
  let w := {v with pc := pc slide 573,reg := set v.reg 0 (a.reg 26)}
  have tag : simple slide a = some v := by
    have rd : fetch a.mem slide a.pc = some 0x52800148 := by
      rw [pos];exact h.word 571 (by decide)
    rw [simple,DeployPhysicalExit.step,rd]
    change some (α:=CPU) {a with pc := a.pc+4,reg := set a.reg 8 10} = _
    rw [pos];rfl
  have code : move slide v = some w := by
    have rd : fetch v.mem slide v.pc = some 0xaa1a03e0 := h.word 572 (by decide)
    rw [move,rd];rfl
  have jump : fetch w.mem slide w.pc = some 0x14000002 := h.word 573 (by decide)
  rw [mark,tag,Option.bind_some,code,Option.bind_some,simple,DeployPhysicalExit.step,jump]
  rfl

theorem executed (h : Image disk a.mem sp slide) (input : Args k sig msg a.mem sp slide r)
    (pos : a.pc = pc slide 571) (stack : a.sp = sp+1216) (ptr : a.reg 19 = r 8)
    (intact : Intact m (sp+1216) r a.mem) :
    ∃ b, run slide a = some b ∧ Rejected a.mem sp r b 10 (a.reg 26) ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  let u := {a with pc := pc slide 575,reg := set (set a.reg 8 10) 0 (a.reg 26)}
  let t := {u with
    pc := pc slide 578
    reg := set u.reg 8 32
    mem := record a.mem (r 8).toNat 10 (a.reg 26)}
  have updated : Image disk t.mem sp slide :=
    h.update input.separate (untouched _ _ _ _)
  have p : u.reg 19 = r 8 := ptr
  have stop : stores slide u = some t := by
    rw [stored (a:=u) h rfl (by rw [p];exact input.separate),p]
    rfl
  have saved : Intact m (sp+1216) r t.mem := by
    intro i lo hi
    exact (untouched _ _ _ _ i (by have := input.apart;omega)).trans (intact i lo hi)
  obtain ⟨b,e,stk,link,mem,_,regs⟩ := DeployConsumerFrame.left
    (a:=t) rfl stack (updated.block 578 8 (by decide)) saved
  have out (i : Nat) (_ : i < sp-1360 ∨ sp+1696 ≤ i)
      (hi : i < (r 8).toNat ∨ (r 8).toNat+24 ≤ i) : b.mem i = a.mem i := by
    rw [mem];exact untouched _ _ _ _ i hi
  refine ⟨b,?_,⟨stk,link,regs,?_,out⟩,input.kept out,?_⟩
  · have start : mark slide a = some u := marked h pos
    rw [run,start,Option.bind_some,stop,Option.bind_some,e]
  · rw [mem];exact written _ _ _ _
  · rw [mem];exact updated

#print axioms marked
#print axioms executed
end Fastpq.Security.DeployConsumerFailure
