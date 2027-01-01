import FastpqDeployDigestBlocks
import FastpqDeployNormalCopyInput

/-! F is the stack pointer immediately after the finalizer call.
P = F+560 is the stack pointer of the next caller. The raw bytes at
F+208 are inputs. P+160 and the later copy destinations are not. -/
namespace Fastpq.Security.DeployFlow.Normal.HashReturn
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open SourceAdmission (Hash)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open Digest (load)
set_option maxRecDepth 19000
set_option maxHeartbeats 800000

def check (disk : Stack) := Digest.check disk && Copy.check disk

structure Input (disk : Stack) (s cache : Nat) (a : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) (h : Hash) : Prop where
  image : Image disk a.mem (a.sp+560-64-528-1216) s
  ready : Ready disk a.mem s cache
  pc : a.pc = s+Digest.entry
  frame : DeployNative.Frame (a.sp+560-64-528) s cache
    (set (set a.reg 1 sigp) 2 (a.sp+920).toUInt64)
  fits : a.sp+1056 < 2^64
  away : a.sp+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp
  scratch : (a.reg 19).toNat = a.sp+720
  base : (a.reg 20).toNat = a.sp
  tag : (a.reg 21).toUInt8 = 255
  x24 : (a.reg 24).toNat = a.sp+920
  raw : get a.mem (a.sp+208) 32 = h.toList
  x22 : load a.mem (a.sp+512) = (a.sp+688).toUInt64
  transaction : load a.mem (a.sp+520) = tx
  fp : load a.mem (a.sp+544) = (a.sp+1040).toUInt64
  lr : load a.mem (a.sp+552) = (s+Copy.entry).toUInt64
  sigFits : tx.toNat+456+16 ≤ 2^64
  keyFits : kp.toNat+33 ≤ 2^64
  descApart : tx.toNat+456+16 ≤ a.sp ∨ a.sp+1056 ≤ tx.toNat+456
  keyApart : kp.toNat+33 ≤ a.sp+560-64-528-2576 ∨ a.sp+1056 ≤ kp.toNat
  sigApart : sigp.toNat+64 ≤ a.sp ∨ a.sp+1056 ≤ sigp.toNat
  sigDesc : get a.mem (tx.toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+640) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig

theorem base {disk : Stack} (ok : check disk = true) :
    Digest.check disk = true ∧ Copy.check disk = true := Bool.and_eq_true_iff.mp ok

theorem aligned {disk s cache kp sigp tx k sig h} {a : CPU}
    (x : Input disk s cache a kp sigp tx k sig h) :
    a.sp%16 = 0 ∧ (a.sp+512)%16 = 0 ∧ (a.sp+560)%16 = 0 := by
  have := x.frame.deep
  have al := x.frame.aligned
  omega

#print axioms base
#print axioms aligned
end Fastpq.Security.DeployFlow.Normal.HashReturn
