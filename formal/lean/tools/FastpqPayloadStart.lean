import FastpqPayloadAdmission

/-! The return from key production on the ordinary single-key path.
The outer caller has a transaction object, a tagged key slice and a
signature slice. No writer bytes, key staging descriptor, saved writer
registers or final digest are required. The key producer, allocation
and provenance of the three objects remain separate obligations. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 630000

structure Start (disk : Stack) (s cache f : Nat) (a : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) : Prop where
  image : DeployConsumer.Image disk a.mem (f+560-64-528-1216) s
  ready : DeployAdmission.Ready disk a.mem s cache
  pc : a.pc = s+0x105bc3d20
  sp : a.sp = f+560
  frame : DeployNative.Frame (f+560-64-528) s cache
    (set (set a.reg 1 sigp) 2 (f+920).toUInt64)
  fits : f+1056 < 2^64
  away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512
  x21 : a.reg 21 = tx
  x22 : a.reg 22 = (f+688).toUInt64
  x24 : a.reg 24 = (f+920).toUInt64
  fp : a.reg 29 = (f+1040).toUInt64
  tag : load a.mem (a.sp+160) = 0xffffffffffffffff
  ptr : load a.mem (a.sp+168) = kp
  len : load a.mem (a.sp+176) = 33
  sigFits : tx.toNat+456+16 ≤ 2^64
  keyFits : kp.toNat+33 ≤ 2^64
  descApart : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456
  keyApart : kp.toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ kp.toNat
  sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat
  sigDesc : get a.mem (tx.toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig

variable {disk : Stack} {s cache f : Nat} {a : CPU} {kp sigp tx : UInt64} {k sig : Bytes}

theorem Start.space (x : Start disk s cache f a kp sigp tx k sig) :
    2608 ≤ f ∧ f%16 = 0 ∧ (f-512)%16 = 0 ∧ (f+560)%16 = 0 := by
  have := x.frame.deep
  have al := x.frame.aligned
  omega

theorem Start.separate (x : Start disk s cache f a kp sigp tx k sig) :
    f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f := by
  have := x.away
  omega

#print axioms Start.space
#print axioms Start.separate
end Fastpq.Security.PayloadNative
