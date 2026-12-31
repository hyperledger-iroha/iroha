import FastpqDeployAdmissionCaller
import FastpqDeployAdmissionInput

/-! Recover the incoming borrowed-signature arguments from the raw
pre-call memory. X20+456 and SP+80 hold pointer-length pairs. SP+112
holds the 32 message bytes. No pre-call value in X0..X3 is used. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployNative (Frame)
open DeployConsumer (Image)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 650000
set_option maxRecDepth 16000

structure Prepared (s cache : Nat) (a : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  frame : Frame (a.sp-528) s cache (set (set a.reg 1 sigp) 2 (a.sp+112).toUInt64)
  stackFits : a.sp+144 ≤ 2^64
  sigFits : (a.reg 20).toNat+456+16 ≤ 2^64
  sigApart : (a.reg 20).toNat+456+16 ≤ a.sp-96 ∨ a.sp ≤ (a.reg 20).toNat+456
  keyFits : kp.toNat+33 ≤ 2^64
  keyApart : kp.toNat+33 ≤ a.sp-528-2576 ∨ a.sp ≤ kp.toNat
  sigDesc : get a.mem ((a.reg 20).toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+80) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig
  message : get a.mem (a.sp+112) 32 = msg.toList

namespace Prepared

theorem descriptor {m : Stack} {p : Nat} {ptr : UInt64} {n : Nat} (bound : n < 2^64)
    (raw : get m p 16 = writeLE 8 ptr.toNat ++ writeLE 8 n) :
    little (get m p 8) = ptr.toNat ∧ little (get m (p+8) 8) = n := by
  have bytes : get m p (writeLE 8 ptr.toNat ++ writeLE 8 n).length =
      writeLE 8 ptr.toNat ++ writeLE 8 n := raw
  have fst : get m p 8 = writeLE 8 ptr.toNat := DeployFile.slice bytes 0 8 (by change 0+8 ≤ (16 : Nat); decide)
  have snd : get m (p+8) 8 = writeLE 8 n := DeployFile.slice bytes 8 8 (by change 8+8 ≤ (16 : Nat); decide)
  rw [fst,snd]
  exact ⟨CompactFields.little_write 8 _ ptr.toNat_lt,CompactFields.little_write 8 _ bound⟩

theorem splitKey {m : Stack} {p : Nat} {k : Bytes} (tagged : get m p 33 = 0 :: k) :
    m p = 0 ∧ get m (p+1) 32 = k := by
  have len : (0 :: k).length = 33 := by rw [← tagged]; simp [WideStack.get]
  have bytes : get m p (0 :: k).length = 0 :: k := by rw [len,tagged]
  have tag : [m p] = [0] := DeployFile.slice bytes 0 1 (by rw [len]; decide)
  have body : get m (p+1) 32 = k.take 32 := DeployFile.slice bytes 1 32 (by rw [len]; decide)
  rw [List.length_cons] at len
  rw [body,List.take_of_length_le (by omega)]
  exact ⟨(List.cons.inj tag).1,rfl⟩

variable {s cache : Nat} {a b : CPU} {kp sigp : UInt64} {k sig : Bytes} {msg : Hash}
private theorem round {x : Nat} (fit : x < 2^64) : x.toUInt64.toNat = x := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit]

theorem incoming (args : Prepared s cache a kp sigp k sig msg) (c : Called s a b) :
    Incoming s cache b kp sigp k sig msg := by
  have top := args.stackFits
  have fit := args.sigFits
  have x0 : (b.reg 0).toNat = (a.reg 20).toNat+456 := by rw [c.x0,round (by omega)]
  have x1 : (b.reg 1).toNat = a.sp+80 := by rw [c.x1,round (by omega)]
  have x2 : (b.reg 2).toNat = a.sp+112 := by rw [c.x2,round (by omega)]
  obtain ⟨ptr,len⟩ := descriptor (by decide) args.sigDesc
  obtain ⟨key,width⟩ := descriptor (by decide) args.keyDesc
  obtain ⟨tag,body⟩ := splitKey args.tagged
  have apart := args.keyApart
  refine ⟨?_,?_,args.keyFits,?_,?_,?_,?_,?_⟩
  · rw [c.stack]
    exact reframe args.frame rfl c.x2
  · refine ⟨?_,?_,?_,?_,?_,?_,?_,?_,?_,?_⟩
    · rw [x0]; exact fit
    · rw [x1]; omega
    · rw [x0,c.stack]; exact args.sigApart
    · rw [x1,c.stack]; omega
    · rw [c.stack]; omega
    · rw [x0,c.memory]; exact ptr
    · rw [x0,c.memory]; exact len
    · rw [x1,c.memory]; exact key
    · rw [x1,c.memory]; exact width
    · rw [c.memory]; exact tag
  · rw [c.stack]; exact apart
  · rw [c.memory]; exact body
  · rw [c.memory]; exact args.signature
  · rw [c.memory,x2]; exact args.message
  · rw [c.x3]; rfl
end Prepared

theorem prepared {disk : Stack} {a : CPU} {s cache : Nat} {kp sigp : UInt64}
    {k sig : Bytes} {msg : Hash} (img : Image disk a.mem (a.sp-528-1216) s)
    (ok : callerCheck disk = true) (pos : a.pc = s+callerEntry)
    (args : Prepared s cache a kp sigp k sig msg) :
    ∃ b, call s a = some b ∧ Called s a b ∧ Incoming s cache b kp sigp k sig msg := by
  obtain ⟨b,run,c⟩ := called img ok pos
  exact ⟨b,run,c,args.incoming c⟩

#print axioms Prepared.descriptor
#print axioms Prepared.splitKey
#print axioms Prepared.incoming
#print axioms prepared
end Fastpq.Security.DeployAdmission
