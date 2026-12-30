import FastpqDeployConsumerEntry

/-! Rejection writes through the indirect result pointer in X19. Word
575 stores X8 and X0. Word 576 replaces W8 with 32. Word 577 stores
that value at offset 16. Each later fetch sees the previous stores. -/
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


def firstStore (slide : Nat) (a : CPU) :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0xa9000268 then
      some {a with pc := a.pc+4, mem := ReturnSave.store a.mem (a.reg 19).toNat (a.reg 8,a.reg 0)}
    else none

def simple (slide : Nat) (a : CPU) :=
  (DeployPhysicalExit.step slide ⟨a,none⟩).map (·.cpu)

def lastStore (slide : Nat) (a : CPU) :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0xf9000a68 then
      some {a with pc := a.pc+4, mem := put a.mem ((a.reg 19).toNat+16) (writeLE 8 (a.reg 8).toNat)}
    else none

def stores (slide : Nat) (a : CPU) :=
  ((firstStore slide a).bind (simple slide)).bind (lastStore slide)

def record (m : Stack) (p : Nat) (x y : UInt64) :=
  put (ReturnSave.store m p (x,y)) (p+16) (writeLE 8 32)

structure Fields (m : Stack) (p : Nat) (x y : UInt64) : Prop where
  first : get m p 8 = writeLE 8 x.toNat
  second : get m (p+8) 8 = writeLE 8 y.toNat
  last : get m (p+16) 8 = writeLE 8 32

theorem written (m : Stack) (p : Nat) (x y : UInt64) : Fields (record m p x y) p x y := by
  constructor <;> simp (disch := simp only [CompactFields.width];omega) only
    [record,ReturnSave.store,ChallengeStack.pair,AffineFrame.apart] <;>
    exact AffineFrame.read _ _ _ _ (CompactFields.width ..)

theorem untouched (m : Stack) (p : Nat) (x y : UInt64) (i : Nat) (sep : i < p ∨ p+24 ≤ i) :
    record m p x y i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [record,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem Image.update (h : Image disk m sp slide) {p : Nat}
    (sep : p+24 ≤ slide+0x100000000 ∨ slide+0x118d08000 ≤ p)
    (same : ∀ i, i < p ∨ p+24 ≤ i → t i = m i) : Image disk t sp slide :=
  ⟨h.accepted,h.layout,h.text.afterReturn (fun i lo hi => same i (by omega))⟩

theorem stored (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 575)
    (sep : (a.reg 19).toNat+24 ≤ slide+0x100000000 ∨ slide+0x118d08000 ≤ (a.reg 19).toNat) :
    stores slide a = some {a with
      pc := pc slide 578
      reg := set a.reg 8 32
      mem := record a.mem (a.reg 19).toNat (a.reg 8) (a.reg 0)} := by
  let c := ReturnSave.store a.mem (a.reg 19).toNat (a.reg 8,a.reg 0)
  let u := {a with pc := pc slide 576,mem := c}
  let t := {u with pc := pc slide 577,reg := set a.reg 8 32}
  have img : Image disk c sp slide := h.update sep (by
    intro i hi
    simp (disch := simp only [CompactFields.width];omega) only
      [c,ReturnSave.store,ChallengeStack.pair,WideStack.outside])
  have f : firstStore slide a = some u := by
    rw [firstStore,pos,h.word _ (by decide)]
    rfl
  have g : simple slide u = some t := by
    have read : fetch u.mem slide u.pc = some 0x52800408 := img.word 576 (by decide)
    rw [simple,DeployPhysicalExit.step,read]
    rfl
  have read : fetch t.mem slide t.pc = some 0xf9000a68 := img.word 577 (by decide)
  rw [stores,f,Option.bind_some,g,Option.bind_some,lastStore,read]
  rfl

#print axioms written
#print axioms untouched
#print axioms Image.update
#print axioms stored
end Fastpq.Security.DeployConsumer
