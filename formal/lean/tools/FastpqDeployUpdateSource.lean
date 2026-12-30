import FastpqDeployUpdateFrame
import FastpqDeployArgsLoad

/-! Read a single borrowed input at the point where it is consumed.
The frame invariant relates each source to the original caller even
after previous calls advanced the physical byte cursor. -/
namespace Fastpq.Security.DeployUpdate
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open PlatformBorrow (sigPtr keyPtr msgPtr Regions)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open DeployArgs (source)
set_option maxHeartbeats 700000
set_option maxRecDepth 26000

structure Input (a : Caller) (b : Stack) (p : Nat) (chunk : Bytes) : Prop where
  apart : PlatformBorrow.Apart a p
  bound : p+32 ≤ 2^64
  live : ∀ i, i < 32 → PlatformSlices.Live a (p+i)
  data : get b p 32 = chunk

theorem inputs {a : Caller} {b : Stack} {sig k msg : Bytes}
    (borrow : ChallengeInputs.Borrow a b sig k msg) :
    Input a b (sigPtr a) (sig.take 32) ∧ Input a b (keyPtr a) k ∧ Input a b (msgPtr a) msg := by
  have room := PlatformBorrow.regions borrow
  exact ⟨⟨room.sigSep, Nat.le_of_lt room.first,fun i hi => .inr (.inl (by omega)),
      PlatformBorrow.prefixBytes borrow⟩,
    ⟨room.keySep,room.second,fun i hi => .inr (.inr (.inl (by omega))),borrow.encoded⟩,
    ⟨room.msgSep,room.third,fun i hi => .inr (.inr (.inr (by omega))),borrow.message⟩⟩

theorem Input.loaded {a : Caller} {b d : Stack} {s cache p : Nat} {chunk raw : Bytes} {m : Process}
    (input : Input a b p chunk) (h : Frame a s cache b m d raw) :
    source m p 32 = some chunk :=
  DeployArgs.source_eq h.live.stored input.bound input.live ((h.sources p input.apart).trans input.data)

#print axioms inputs
#print axioms Input.loaded
end Fastpq.Security.DeployUpdate
