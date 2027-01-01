import FastpqDeployAdmissionDescriptors
import FastpqDeployAdmissionPath

/-! The general call accepts descriptors for the signature and tagged
public key. The digest address and byte count arrive in X2 and X3.
No coordinate, validity bit or return state is supplied by the caller. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU)
open DeployNative (Frame)
open WideStack (get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)

structure Incoming (s cache : Nat) (a : CPU) (keyPtr sigPtr : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  frame : Frame (a.sp-528) s cache (GuardSave.set a.reg 1 sigPtr)
  desc : Descriptors a keyPtr sigPtr
  keyFits : keyPtr.toNat+33 ≤ 2^64
  keyApart : keyPtr.toNat+33 ≤ a.sp-528-2576 ∨ a.sp ≤ keyPtr.toNat
  key : get a.mem (keyPtr.toNat+1) 32 = k
  signature : get a.mem sigPtr.toNat 64 = sig
  message : get a.mem (a.reg 2).toNat 32 = msg.toList
  length : (a.reg 3).toNat = 32

theorem widths {s cache a keyPtr sigPtr k sig msg} (args : Incoming s cache a keyPtr sigPtr k sig msg) :
    k.length = 32 ∧ sig.length = 64 := by
  rw [← args.key,← args.signature]
  simp [WideStack.get]

#print axioms widths
end Fastpq.Security.DeployAdmission
