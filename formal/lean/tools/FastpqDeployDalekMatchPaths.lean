import FastpqDeployDalekMatchCalls

/-! Both calls take the same branches when the initial memory is extended.
An initialized option tag selects the same return path. -/
namespace Fastpq.Security.DeployDalekExtension
open DeployDalekMachine (Mem State size half load write)
open DeployDalekCalls
open DeployDalekSticky (Sticky)
open DeployDalekWords (powLast powLastEntry)
open DeployWords (decompress decompressEntry smallOrder smallOrderEntry)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

variable {s t u v : State} {call : Calls}

theorem Stable.leaves : Stable DeployDalekCalls.leaves := by
  intro s t pc m ok
  unfold DeployDalekCalls.leaves at ok ⊢
  split at ok <;> rename_i h <;> simp only [h,↓reduceIte] at ok ⊢
  · exact m.leaf _ _ ok
  split at ok <;> rename_i k <;> simp only [k,↓reduceIte] at ok ⊢
  · exact m.leaf _ _ ok
  split at ok <;> rename_i l <;> simp only [l,↓reduceIte] at ok ⊢
  · exact m.leaf _ _ ok
  split at ok <;> rename_i a <;> simp only [a,↓reduceIte] at ok ⊢
  · exact m.leaf _ _ ok
  split at ok <;> rename_i b <;> simp only [b,↓reduceIte] at ok ⊢
  · exact m.squares ok
  · exact Stable.noneLeft _ m ok

theorem Stable.fields : Stable DeployDalekCalls.fields := by
  intro s t pc m ok
  unfold DeployDalekCalls.fields at ok ⊢
  split at ok <;> rename_i h <;> simp only [h,↓reduceIte] at ok ⊢
  · exact m.block DeployDalekSticky.leaves Stable.leaves _ _ ok
  split at ok <;> rename_i k <;> simp only [k,↓reduceIte] at ok ⊢
  · exact m.block DeployDalekSticky.leaves Stable.leaves _ _ ok
  · exact Stable.leaves _ m ok

theorem Stable.ratio : Stable DeployDalekCalls.ratio := by
  intro s t pc m ok
  unfold DeployDalekCalls.ratio at ok ⊢
  split at ok <;> rename_i h <;> simp only [h,↓reduceIte] at ok ⊢
  · exact m.block DeployDalekSticky.fields Stable.fields _ _ ok
  · exact Stable.fields _ m ok

theorem Stable.curve : Stable DeployDalekCalls.curve := by
  intro s t pc m ok
  unfold DeployDalekCalls.curve at ok ⊢
  split at ok <;> rename_i h <;> simp only [h,↓reduceIte] at ok ⊢
  · exact m.block DeployDalekSticky.ratio Stable.ratio _ _ ok
  · exact Stable.ratio _ m ok

theorem Match.start (m : Match s t) (ok : (DeployDalekCalls.start s).ok = true) :
    Match (DeployDalekCalls.start s) (DeployDalekCalls.start t) :=
  m.block DeployDalekSticky.curve Stable.curve _ _ ok

def exitCode (s : State) :=
  if s.x 8%half = 0 then next curve (decompressEntry+304) decompress[76]! s
  else block curve (decompressEntry+48) ((decompress.drop 12).take 63) s

theorem Match.branch (m : Match s t) (ok : (exitCode s).ok = true) :
    Match (exitCode s) (exitCode t) := by
  unfold exitCode at ok ⊢
  rw [← m.x 8]
  by_cases z : s.x 8%half = 0 <;> simp only [z,↓reduceIte] at ok ⊢
  · exact m.next Stable.curve _ _ ok
  · exact m.block DeployDalekSticky.curve Stable.curve _ _ ok

theorem Match.finish (m : Match s t) (ok : (DeployDalekCalls.finish s).ok = true) :
    Match (DeployDalekCalls.finish s) (DeployDalekCalls.finish t) := by
  have good : (exitCode s).ok = true := prior (DeployDalekSticky.block DeployDalekSticky.curve
    (decompressEntry+308) (decompress.drop 77) (exitCode s)) ok
  exact (m.branch good).block DeployDalekSticky.curve Stable.curve _ _ ok

theorem Match.decompress (m : Match s t) (ok : (DeployDalekCalls.finish (DeployDalekCalls.start s)).ok = true) :
    Match (DeployDalekCalls.finish (DeployDalekCalls.start s)) (DeployDalekCalls.finish (DeployDalekCalls.start t)) :=
  (m.start (prior (DeployDalekSticky.finish _) ok)).finish ok

theorem Match.inspect (m : Match s t) (q : Match u v) {b : UInt32}
    (ok : DeployDalekCalls.inspect s (compareXY u) = some b) :
    DeployDalekCalls.inspect t (compareXY v) = some b := by
  have valid : (conclude (compareXY u)).ok = true := by
    unfold DeployDalekCalls.inspect at ok
    dsimp only at ok
    split at ok
    · rename_i check
      exact check.2.2.2.1
    · cases ok
  have cmp : Match (compareXY u) (compareXY v) := q.block DeployDalekSticky.fields
    Stable.fields _ _ (prior (DeployDalekSticky.conclude _) valid)
  have endp : Match (conclude (compareXY u)) (conclude (compareXY v)) :=
    cmp.block DeployDalekSticky.fields Stable.fields _ _ valid
  unfold DeployDalekCalls.inspect at ok ⊢
  simp only [cmp.g,cmp.sp,cmp.mem.size,endp.ok,m.preserved endp,endp.x] at ok
  exact ok

#print axioms Stable.curve
#print axioms Match.finish
#print axioms Match.decompress
#print axioms Match.inspect
end Fastpq.Security.DeployDalekExtension
