import FastpqDeployCallerMachine

/-! Compute the caller observations up to the branch into padding.
The counter load uses the stack after six stores. The last STP uses
vectors loaded before the length arithmetic. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open ContextFrame (move copy suffix counters)
set_option maxRecDepth 34000
set_option maxHeartbeats 1900000

structure Call where
  pc : Nat
  lr : Nat
  buffer : Nat
  trailer : Nat
  width : Nat
  result : Nat
  saved : Nat
  mem : Stack

def readCall (v : Nat × State) : Call :=
  ⟨v.1,v.2.x 30,v.2.x 0,v.2.x 1,v.2.x 2,v.2.x 8,v.2.x 21,v.2.mem⟩

def stores (s : Stack) :=
  let a := put s 432 (get s 224 32)
  let b := put a 464 (get a 256 16)
  let c := put b 480 (get a 272 16 ++ get s 288 16)
  let d := put c 368 (get c 160 32)
  let e := put d 400 (get d 192 32)
  put e 304 (get e 96 32)

def lengthBytes (used count : Nat) :=
  let n := used * 8 % 2^64 + (count * 1024 % 2^64)
  let high := (used/2^61 + count/2^54 + n/2^64) % 2^64
  writeLE 8 (rev64 high) ++ writeLE 8 (rev64 (n%2^64))

def snapshot (base pc : Nat) (s : Stack) : Call :=
  let m := stores s
  let length := lengthBytes (little (get m 496 8)) (little (get m 504 8))
  let out := put (put m 336 (get m 128 32)) 32 length
  ⟨pc+116+22844,pc+120,((base+304)%2^64+64)%2^64,(base+32)%2^64,16,
    (base+512)%2^64,(base+512)%2^64,out⟩

theorem reduced (base pc : Nat) (t : State) :
    (run base pc t program).map readCall = some (snapshot base pc t.mem) := by
  rfl

#print axioms reduced
end Fastpq.Security.DeployCaller
