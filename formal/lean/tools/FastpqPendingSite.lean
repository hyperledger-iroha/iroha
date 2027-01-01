import FastpqPendingRoute

/-! Preservation of the resolved copy route at the actual caller.
The updated counter and cleared block lie in the finalizer frame,
away from the loaded image. -/
namespace Fastpq.Security.PendingCopy.Route
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open PayloadNative (Checked Start Workspace)
open PayloadNative.Middle (Issued used)
open DeployService (Locations)
set_option maxRecDepth 18000
set_option maxHeartbeats 650000

variable {disk : Stack} {s cache f : Nat} {a b call : CPU}
  {kp sigp tx : UInt64} {k sig : Bytes}

theorem site (ok : Checked disk) (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig)
    (issue : Issued s b call) (loc : Locations s cache) :
    via call.mem s call.pc = some (ImportLoader.entry cache .copy) := by
  have unchanged (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      call.mem i = b.mem i := by
    have away := x.away
    have frame := w.frame
    rw [issue.memory]
    exact PayloadNative.Middle.kept b i (by omega)
  have img := w.retained.executable
  have binding := PayloadNative.ready ok.base img w.retained.bindings unchanged
  rw [issue.pc]
  exact routed ok.base (PayloadNative.image img unchanged) binding loc

theorem bounds (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig)
    (issue : Issued s b call) (n : used b ≤ 128) :
    (call.reg 1).toNat + (call.reg 2).toNat ≤ (call.reg 0).toNat ∧
    (call.reg 0).toNat + (call.reg 2).toNat < 2^64 ∧ (call.reg 1).toNat < 2^64 := by
  have frame := w.frame
  have fits := x.fits
  rw [issue.x0,issue.x1,issue.x2]
  omega

#print axioms site
#print axioms bounds
end Fastpq.Security.PendingCopy.Route
