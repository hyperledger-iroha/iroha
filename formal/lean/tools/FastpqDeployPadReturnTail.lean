import FastpqDeployPadReturnFrame

/-! Follow the block loads, unaligned stores, cursor reset, tag store,
forward branch and return in the deployed padding routine. The two
fetched slices are indexed by their original instruction offsets. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open NoritoProof (Bytes)
open DeployService (Resident)
open DeployHash (padEntry pad)
open ContextPad (CPU)
set_option maxRecDepth 36000
set_option maxHeartbeats 1900000

structure Writes where
  sp : Nat
  pc : Nat
  x21 : Nat
  dst : Nat
  used : Nat
  object : Bytes

def restore (s : Nat) (r : CPU) (stack : Nat → Option (Nat × Nat)) (block : Bytes)
    (copy ret : List Nat) : Option Writes := do
  guard (r.pc = 27)
  let next := r.pc+1
  let t := {r with pc := next, saved := {r.saved with x30 := s+padEntry+4*next}, stack, buf := block}
  let code := List.replicate 28 0 ++ copy ++ List.replicate 89 0 ++ ret
  let out ← ContextPad.run code [] 16 t 22
  let pc ← out.returned
  let object ← ContextPad.output out
  return ⟨out.sp,pc,out.saved.x21,r.saved.x19,out.used,object⟩

def tail (s : Nat) (m : Process) (r : CPU) (stack : Nat → Option (Nat × Nat)) (block : Bytes) :
    Option Writes := do
  let copy ← padWords s m (r.pc+1) 15
  let ret ← padWords s m 132 7
  restore s r stack block copy ret

private theorem steps (base s : Nat) (buf block : Bytes) :
    restore s (atCopy base s buf) (slots (base+512) (link s)) block
      ((pad.drop 28).take 15) ((pad.drop 132).take 7) =
        some ⟨464,link s,base+512,976,0,0 :: ContextPad.collect block⟩ := by rfl

theorem returned {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (buf block : Bytes) (len : block.length = 128) :
    tail s m (atCopy (sp a) s buf) (slots (sp a+512) (link s)) block =
      some ⟨464,link s,sp a+512,976,0,0 :: block⟩ := by
  have first := padWords_eq img ok h 28 15 (by rw [DeployHash.lengths.1]; decide)
  have last := padWords_eq img ok h 132 7 (by rw [DeployHash.lengths.1]; decide)
  simp only [tail,show (atCopy (sp a) s buf).pc+1 = 28 by rfl,first,last,Option.bind_eq_bind,
    Option.bind_some,steps,ContextPad.copied block len]

#print axioms returned
end Fastpq.Security.DeployPadReturn
