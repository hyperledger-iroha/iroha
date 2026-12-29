import FastpqCallerInput
import FastpqGuardEntry

/-! Commit the validator and constructor results to the caller's existing
mapping. The footprint proof for each stage limits all changes to the
reserved stack. No stage can fill a missing cell or change a permission. -/
namespace Fastpq.Security.CallerMemory
open IteratorMapping (Process)
open PlatformProcess (bytes replace allow)
open CallerInput (Loaded External)
open SignatureExit (outer)
open GuardBorrow (Unchanged)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

/-- Check the complete normalized frame and argument spans before
projecting the process into the byte semantics of the two callees. -/
def available (m : Process) : Bool :=
  allow m false 4160 32 && allow m false 8192 64 && allow m false 12288 32 &&
  allow m false 62688 2848 && allow m true 62688 2848

variable {m : Process} {v : Stack} {sig key msg : Bytes}

theorem granted (h : Loaded m sig key msg) : available m = true := by
  have rd (p n : Nat) (fit : p+n ≤ 2^64) (all : ∀ i, i < n → External (p+i)) :
      allow m false p n = true :=
    PlatformProcess.allowed fit (fun i hi => ⟨_,h.external _ (all i hi),by simp [PlatformProcess.permit,IteratorMapping.readable]⟩)
  have stack (wr : Bool) : allow m wr 62688 2848 = true := by
    apply PlatformProcess.allowed (by decide)
    intro i hi
    refine ⟨_,h.stack _ (by omega),?_⟩
    cases wr <;> simp [PlatformProcess.permit,IteratorMapping.readable,IteratorMapping.writable,IteratorMapping.executable]
  simp only [available,Bool.and_eq_true]
  exact ⟨⟨⟨⟨rd _ _ (by decide) (by intro i hi; left; omega),
    rd _ _ (by decide) (by intro i hi; right; left; omega)⟩,
    rd _ _ (by decide) (by intro i hi; right; right; omega)⟩,stack false⟩,stack true⟩

theorem outside (locality : Unchanged outer (bytes m) v) (p : Nat)
    (away : p < 62688 ∨ 65536 ≤ p) : replace m v p = m p := by
  rw [PlatformProcess.replace_at,locality p away,← PlatformProcess.replace_at,
    PlatformProcess.replace_bytes]

theorem projected (h : Loaded m sig key msg) (locality : Unchanged outer (bytes m) v) :
    bytes (replace m v) = v := by
  funext p
  by_cases hit : 62688 ≤ p ∧ p < 65536
  · rw [bytes,PlatformProcess.replace_at,h.stack p hit]
    rfl
  · have gap : p < 62688 ∨ 65536 ≤ p := by omega
    rw [bytes,outside locality p gap]
    exact (locality p gap).symm

private theorem keep {p} (can : IteratorProcess.CanStore m p) (v : Stack) :
    IteratorProcess.CanStore (replace m v) p := by
  intro i hi
  obtain ⟨c,found,wr,rd⟩ := can i hi
  rw [PlatformProcess.replace_at,found]
  exact ⟨_,rfl,wr,rd⟩

theorem preserved (h : Loaded m sig key msg) (locality : Unchanged outer (bytes m) v) :
    Loaded (replace m v) sig key msg := by
  have ro : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false →
      replace m v p = m p := by
    intro p c hit perm
    apply outside locality
    apply Classical.byContradiction
    intro gap
    rw [h.stack p (by omega)] at hit
    cases hit
    simp [IteratorMapping.writable] at perm
  refine ⟨?_,⟨GuardDalekLink.preserved h.resident.code ro,
    PlatformLink.retained h.resident.host (fun p c _ _ => ro p c),?_,?_⟩,?_,?_⟩
  · rw [projected h locality]
    exact GuardBorrow.preserved h.args locality
  · intro p live
    rw [projected h locality,PlatformProcess.replace_at,h.resident.data p live]
    rfl
  · intro site
    have stk := h.resident.stacks site
    exact ⟨stk.room,stk.aligned,stk.fits,keep stk.low _,keep stk.high _,stk.sep⟩
  · intro p hp
    rw [projected h locality,PlatformProcess.replace_at,h.stack p hp]
    rfl
  · intro p hp
    rw [projected h locality,PlatformProcess.replace_at,h.external p hp]
    rfl

end Fastpq.Security.CallerMemory
