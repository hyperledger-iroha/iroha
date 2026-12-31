import FastpqDeploySigMap
import FastpqDeployPadReturnWrite

/-! Read-only coordinates remain visible through every local write and
each checked patch in the caller or the compressor spill area. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open PlatformSlices (Live)
open NoritoProof (Bytes)

structure Key (a : Caller) (b : Stack) (m : Process) : Prop where
  apart : (a.reg 0).toNat+64 ≤ sp a-80 ∨ sp a+641 ≤ (a.reg 0).toNat
  outside : ∀ i, i < 64 → ¬ Live a ((a.reg 0).toNat+i)
  rd : allow m false (a.reg 0).toNat 64 = true
  eq : get (bytes m) (a.reg 0).toNat 64 = get b (a.reg 0).toNat 64

variable {a : Caller} {s cache : Nat} {b : Stack} {m t : Process}

theorem Space.coordinates (h : Space a s cache)
    (rd : allow m false (a.reg 0).toNat 64 = true)
    (eq : get (bytes m) (a.reg 0).toNat 64 = get b (a.reg 0).toNat 64) :
    Key a b m := by
  refine ⟨?_,fun i hi => h.live _ (.inr ⟨by omega,by omega⟩),rd,eq⟩
  apply Classical.byContradiction
  intro hit
  have := h.frame (max (a.reg 0).toNat (sp a-1696)) (.inr ⟨by omega,by omega⟩)
  omega

theorem Key.kept (k : Key a b m) (same : allow t = allow m)
    (data : get (bytes t) (a.reg 0).toNat 64 = get (bytes m) (a.reg 0).toNat 64) :
    Key a b t :=
  ⟨k.apart,k.outside,by rw [same,k.rd],data.trans k.eq⟩

theorem Key.patch (k : Key a b m) (p : Nat) (v : Bytes)
    (lo : sp a - 80 ≤ p) (hi : p+v.length ≤ sp a + 641) :
    Key a b (DeployPadReturn.patch m p v) := by
  have := k.apart
  exact k.kept (DeployPadReturn.patch_allow _ _ _) (DeployPadReturn.patch_away _ _ _ _ _ (by omega))

theorem Key.changed {f : Stack → Stack} (k : Key a b m) (act : PlatformLocal.Local a f) :
    Key a b (PlatformCoherence.changeData m f) := by
  refine k.kept (PlatformProcess.allow_replace _ _) ?_
  apply List.map_congr_left
  intro i hi
  have same : PlatformCoherence.changeData m f ((a.reg 0).toNat+i) = m ((a.reg 0).toNat+i) := by
    rw [PlatformCoherence.changeData,PlatformProcess.replace_at,
      act.outside _ _ (k.outside i (List.mem_range.mp hi)),
      ← PlatformProcess.replace_at,PlatformProcess.replace_bytes]
  simp only [bytes,same]

#print axioms Space.coordinates
#print axioms Key.kept
#print axioms Key.patch
#print axioms Key.changed
end Fastpq.Security.DeploySig
