import FastpqDeployConsumerRestored

/-! The branch at 567 targets the start of the next verifier routine.
It uses a negative displacement and links to 568. -/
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

open SignatureInput (Point)
variable {q : Point}

def verifier : Nat := 0x100253d68
def moveArgs (slide : Nat) (a : CPU) :=
  (instructions a.mem slide a.pc 4).bind (GuardSave.run a)

def send (slide : Nat) (a : CPU) := (moveArgs slide a).bind (link slide)

theorem callee (slide : Nat) :
    GuardControl.target (pc slide 567) words[567]! = slide+verifier := by
  rw [show pc slide 567 = slide+(entry+4*567) by unfold pc;omega,
      GuardControl.shifted slide _ _ (by decide)]
  rfl

def moved (slide : Nat) (a : CPU) : CPU :=
  {a with
    pc := pc slide 567
    reg := set (set (set (set a.reg 0 (a.sp+112).toUInt64) 1 (a.reg 24)) 2 (a.reg 23)) 3 (a.reg 22)}

theorem arguments (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 563) :
    moveArgs slide a = some (moved slide a) := by
  have sites : ((words.drop 563).take 4).mapM GuardSave.decode =
      some [.addSP 0 112,.mov 1 24,.mov 2 23,.mov 3 22] := by rfl
  rw [moveArgs,pos,h.block 563 4 (by decide),Option.bind_some,GuardSave.run,sites,Option.map_some]
  change some (α:=CPU) {moved slide a with pc := a.pc+16} = _
  rw [pos];rfl

theorem sent (h : Image disk a.mem sp slide) (pos : a.pc = pc slide 563) :
    send slide a = some {moved slide a with
      pc := slide+verifier
      reg := set (moved slide a).reg 30 (pc slide 568).toUInt64} := by
  rw [send,arguments h pos,Option.bind_some,link]
  have f : fetch (moved slide a).mem slide (moved slide a).pc = some words[567]! :=
    h.word 567 (by decide)
  rw [f,Option.bind_some,selected (show words[567]!/2^26 = 37 by decide),
      show (moved slide a).pc = pc slide 567 from rfl,callee]
  rfl

structure AtVerifier (k sig msg : Bytes) (sp slide : Nat) (r : Bank) (q : Point) (t : CPU) : Prop where
  address : t.pc = slide+verifier
  back : (t.reg 30).toNat = pc slide 568
  stack : t.sp = sp+1216
  result : t.reg 19 = r 8
  buffer : (t.reg 0).toNat = t.sp+112
  key : get t.mem (t.reg 0).toNat 96 = encoding q ++ k
  signature : get t.mem (t.reg 1).toNat 64 = sig
  message : get t.mem (t.reg 2).toNat msg.length = msg
  length : (t.reg 3).toNat = msg.length

#print axioms callee
#print axioms arguments
#print axioms sent
end Fastpq.Security.DeployConsumer
