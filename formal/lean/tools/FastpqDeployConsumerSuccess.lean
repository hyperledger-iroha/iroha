import FastpqDeployConsumerReturn

/-! The adapter's success path writes a single all-ones word at the
indirect result address. The branch back to the shared epilogue is
fetched from the updated memory, as are all eight epilogue words. -/
namespace Fastpq.Security.DeployConsumerSuccess
open DeployConsumer (pc Image Args)
open DeployConsumerFrame (Intact leave)
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000

/-- STR Xt, [Xn, #imm12 * 8] with general-purpose registers. -/
def store (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    let t := w%32
    let n := w/32%32
    if w/2^22 = 0xf9000000/2^22 ∧ t < 31 ∧ n < 31 then
      let p := (a.reg n).toNat+8*(w/1024%4096)
      some {a with pc := a.pc+4,mem := put a.mem p (writeLE 8 (a.reg t).toNat)}
    else none

def jump (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w/2^26 = 5 then some {a with pc := GuardControl.target a.pc w} else none

def run (slide : Nat) (a : CPU) : Option CPU :=
  (((DeployPhysical.write slide a).bind (store slide)).bind (jump slide)).bind (leave slide)

structure Returned (m : Stack) (sp : Nat) (r : Bank) (a b : CPU) : Prop where
  stack : b.sp = sp+1696
  link : b.pc = (r 30).toNat
  regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = r i
  status : b.reg 0 = a.reg 0
  value : get b.mem (r 8).toNat 8 = writeLE 8 0xffffffffffffffff
  tail : get b.mem ((r 8).toNat+8) 16 = get a.mem ((r 8).toNat+8) 16
  outside : ∀ i, i < (r 8).toNat ∨ (r 8).toNat+8 ≤ i → b.mem i = a.mem i
  intact : Intact m (sp+1216) r b.mem

variable {disk m : Stack} {sp slide : Nat} {r : Bank} {a : CPU} {k sig msg : Bytes}

theorem executed (h : Image disk a.mem sp slide) (input : Args k sig msg a.mem sp slide r)
    (pos : a.pc = pc slide 586) (stack : a.sp = sp+1216) (ptr : a.reg 19 = r 8)
    (intact : Intact m (sp+1216) r a.mem) :
    ∃ b, run slide a = some b ∧ Returned m sp r a b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  let u := {a with pc := pc slide 587,reg := set a.reg 8 0xffffffffffffffff}
  let v := {u with pc := pc slide 588,mem := put a.mem (r 8).toNat (writeLE 8 0xffffffffffffffff)}
  let t := {v with pc := pc slide 578}
  have mov : DeployPhysical.write slide a = some u := by
    rw [DeployPhysical.write,pos,h.word 586 (by decide)]
    rfl
  have str : store slide u = some v := by
    have read : fetch u.mem slide u.pc = some 0xf9000268 := h.word 587 (by decide)
    rw [store,read]
    change some (α:=CPU) {u with
      pc := pc slide 588
      mem := put a.mem (a.reg 19).toNat (writeLE 8 0xffffffffffffffff)} = _
    rw [ptr]
  have same (i : Nat) (sep : i < (r 8).toNat ∨ (r 8).toNat+8 ≤ i) : v.mem i = a.mem i :=
    WideStack.outside _ _ _ _ (by rw [CompactFields.width];exact sep)
  have img : Image disk v.mem sp slide := h.update input.separate (fun i _ => same i (by omega))
  have branch : jump slide v = some t := by
    have read : fetch v.mem slide v.pc = some 0x17fffff6 := img.word 588 (by decide)
    rw [jump,read]
    change some (α:=CPU) {v with pc := GuardControl.target (pc slide 588) 0x17fffff6} = _
    have back : GuardControl.target (pc slide 588) 0x17fffff6 = pc slide 578 := by
      simp only [GuardControl.target,pc,↓reduceIte,Nat.reducePow,Nat.reduceMod,
        Nat.reduceLT,Nat.reduceMul]
      omega
    rw [back]
  have keep : Intact m (sp+1216) r t.mem := by
    intro i lo hi
    exact (same i (by have := input.apart;omega)).trans (intact i lo hi)
  obtain ⟨b,e,stk,link,mem,code,regs⟩ := DeployConsumerFrame.left
    (a:=t) rfl stack (img.block 578 8 (by decide)) keep
  refine ⟨b,?_,⟨stk,link,regs,code,?_,?_,?_,?_⟩,?_,?_⟩
  · rw [run,mov,Option.bind_some,str,Option.bind_some,branch,Option.bind_some,e]
  · rw [mem];exact AffineFrame.read _ _ _ _ (CompactFields.width ..)
  · rw [mem];exact AffineFrame.apart _ _ _ _ _ (.inr (by rw [CompactFields.width];exact Nat.le_refl _))
  · rw [mem];exact same
  · rw [mem];exact keep
  · rw [mem];exact input.kept (fun i _ _ => same i (by omega))
  · rw [mem];exact img

#print axioms executed
end Fastpq.Security.DeployConsumerSuccess
