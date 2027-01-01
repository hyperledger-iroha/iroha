import FastpqDeployFlowPlaced

/-! State at the first instruction after the finalizer call. F denotes
the current SP and P = F+784 the outer caller's SP. The 32 input bytes
are the raw output at F+208. Neither return slot has been initialized
by this slice yet. These hypotheses concern memory, not how the encoder,
finalizer or descriptor producer computed the bytes. -/
namespace Fastpq.Security.DeployFlow.Digest
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (writeLE little)
open DeployConsumer (Image)
open DeployAdmission (Ready)

def entry : Nat := 0x105169c70
def bridge : Nat := 0x105b6cf20
def inspect : Nat := 0x101996394
def load (m : Stack) (p : Nat) : UInt64 := (little (get m p 8)).toUInt64

/-- Only X1 and X2 are observed by Frame. -/
def pointers (p : Nat) (sigp : UInt64) : Bank :=
  set (set (fun _ => 0) 1 sigp) 2 (p+112).toUInt64

structure Input (disk : Stack) (s cache : Nat) (a : CPU) (kp sigp tx dst : UInt64)
    (k sig : Bytes) (h : Hash) : Prop where
  image : Image disk a.mem (a.sp+784-528-1216) s
  ready : Ready disk a.mem s cache
  pc : a.pc = s+entry
  aligned : a.sp%16 = 0
  fits : a.sp+784+368 < 2^64
  away : a.sp+784+368 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp
  scratch : (a.reg 19).toNat = a.sp+560
  base : (a.reg 20).toNat = a.sp
  tag : (a.reg 21).toUInt8 = 255
  length : a.reg 23 = 33
  raw : get a.mem (a.sp+208) 32 = h.toList
  innerLR : load a.mem (a.sp+552) = (s+bridge).toUInt64
  outPtr : load a.mem (a.sp+536) = (a.sp+784+160).toUInt64
  copyPtr : load a.mem (a.sp+512) = (a.sp+784+112).toUInt64
  keyPtr : load a.mem (a.sp+520) = kp
  outerLR : load a.mem (a.sp+776) = (s+inspect).toUInt64
  framePtr : load a.mem (a.sp+768) = (a.sp+784+352).toUInt64
  result : load a.mem (a.sp+760) = dst
  transaction : load a.mem (a.sp+752) = tx
  frame : DeployNative.Frame (a.sp+784-528) s cache (pointers (a.sp+784) sigp)
  sigFits : tx.toNat+456+16 ≤ 2^64
  sigApart : tx.toNat+456+16 ≤ a.sp ∨ a.sp+784+368 ≤ tx.toNat+456
  keyFits : kp.toNat+33 ≤ 2^64
  keyApart : kp.toNat+33 ≤ a.sp+784-528-2576 ∨ a.sp+784+368 ≤ kp.toNat
  sigAway : sigp.toNat+64 ≤ a.sp ∨ a.sp+784+368 ≤ sigp.toNat
  sigDesc : get a.mem (tx.toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+784+80) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig

/-- Bounds for the local record, the two restores and the second return
object, including the final byte one past the later verifier slot. -/
theorem Input.ranges {s cache : Nat} {disk : Stack} {a : CPU}
    {kp sigp tx dst : UInt64} {k sig : Bytes} {h : Hash}
    (x : Input disk s cache a kp sigp tx dst k sig h) :
    a.sp%16 = 0 ∧ (a.sp+512)%16 = 0 ∧ (a.sp+560)%16 = 0 ∧ (a.sp+784)%16 = 0 ∧
    a.sp+240 ≤ a.sp+512 ∧ a.sp+560+33 ≤ a.sp+752 ∧ a.sp+784+193 < 2^64 ∧
    s%4 = 0 ∧ s+0x105b6cff4 < 2^64 := by
  have fit : s+0x118d08000 ≤ 2^64 := x.image.layout.fits
  have page := x.image.layout.page
  have := x.aligned
  have := x.fits
  omega

#print axioms Input.ranges
end Fastpq.Security.DeployFlow.Digest
