/-! Displacement of a block of Mach-O pointer rebase operations.
The caller splits only at instruction boundaries. Pack the bytes of each
block little endian with a high sentinel byte of 1. Success requires
consuming exactly the block, including every ULEB operand. The two
segment setters and DONE sit outside these straight-line blocks.
The pinned file uses ULEB operands of at most three bytes.

TODO: connect segment mapping and dyld's in-process writes to this
bytecode semantics for the deployed loader. -/

namespace Fastpq.Security.DeployTapeRebase
set_option maxHeartbeats 3000000
set_option maxRecDepth 32768
structure Step where
  tail : Nat
  count : Nat
  skip : Nat
  gap : Nat
def leb (x : Nat) : Option (Nat × Nat) :=
  let a := x%256
  let b := (x/256)%256
  let c := (x/65536)%256
  if a < 128 then some (a,x/256)
  else if b < 128 then some (a-128+128*b,x/65536)
  else if c < 128 then some (a-128+128*(b-128)+16384*c,x/16777216)
  else none
def instruction (x : Nat) : Option Step :=
  let op := x%256
  let t := x/256
  if op/16 = 4 then some ⟨t,0,0,8*(op%16)⟩
  else if op/16 = 5 then some ⟨t,op%16,0,0⟩
  else do
    let (n,rest) ← leb t
    if op = 112 then some ⟨rest,1,n,0⟩
    else if op = 128 then
      let (skip,tail) ← leb rest
      some ⟨tail,n,skip,0⟩
    else if op = 96 then some ⟨rest,n,0,0⟩
    else if op = 48 then some ⟨rest,0,0,n⟩
    else none

def span : Nat → Nat → Nat → Option Nat
  | 0,x,a => if x=1 then some a else none
  | f+1,x,a => match instruction x with
    | none => none
    | some s => span f s.tail (a+s.count*(s.skip+8)+s.gap)

#print axioms span
end Fastpq.Security.DeployTapeRebase
