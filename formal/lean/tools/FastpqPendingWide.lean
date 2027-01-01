import FastpqPendingTail

/-! A gap of 1 to 32 bytes and a limit of 128 bytes permit at most
two iterations before the final pair. Every path returns within the
same fuel as the existing short-copy proof. -/
namespace Fastpq.Security.PendingCopy.Wide
open IteratorMapping (Process)
open PlatformCPU (State Result limit)
open PlatformLink (fetch)
open PendingCopy.Link (Mapped)
set_option maxRecDepth 18000
set_option maxHeartbeats 900000
noncomputable section

theorem executed {allow : Access} {m : Process} {cache : Nat} {s : State}
    (h : Mapped m cache) (safe : Safe allow s) (pos : s.pc = 0) :
    run allow (fetch m cache .copy) s (start s) 67 = some (result s) := by
  have high := safe.hi
  have low := safe.lo
  let j := gap s.x0
  obtain ⟨one,max,_⟩ := distance s.x0
  have g : 1 ≤ j ∧ j ≤ 32 := ⟨one,max⟩
  rw [forward h safe pos 56,aligned h safe 45]
  by_cases first : j+64 < s.x2
  · rw [loop h safe j 32 g.2 (by omega) first 39]
    by_cases second : j+32+64 < s.x2
    · rw [loop h safe (j+32) (j+32) (by omega) (by omega) second 33]
      exact tail h safe (j+32+32) (j+32+32) (by omega) (by omega) (by omega) (by omega) 27
    · exact tail h safe (j+32) (j+32) (by omega) (by omega) (by omega) second 33
  · exact tail h safe j 32 g.2 (by omega) (by omega) first 39

#print axioms executed
end
end Fastpq.Security.PendingCopy.Wide
