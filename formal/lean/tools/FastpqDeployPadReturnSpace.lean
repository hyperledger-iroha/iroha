import FastpqDeployCallerCommit
import FastpqDeployCallerCalls
import FastpqDeployCallerCompress

/-! The padding callee saves register pairs below the caller's stack
pointer and returns a tag and 128 bytes above the existing 512-byte
mapping. Both intervals lie inside the adapter workspace. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open ImportLoader (dyld platform)
open DeployService (Inside)

/-- Extend only the save area and result object. -/
def extra (a : Caller) (b : Stack) (prior : Process) : Process := fun i =>
  if (sp a-80 ≤ i ∧ i < sp a) ∨ (sp a+512 ≤ i ∧ i < sp a+641) then
    some ⟨b i,3,none⟩
  else prior i

structure Space (a : Caller) (s cache : Nat) : Prop where
  low : 464 ≤ sp a
  room : sp a+641 < 2^64
  exe : ∀ i, sp a-80 ≤ i → i < sp a+641 → ¬ Inside s i
  lib : ∀ i, sp a-80 ≤ i → i < sp a+641 → i < platform cache ∨ platform cache+0x9554 ≤ i

theorem space {a : Caller} {p s cache : Nat} (gap : DeployService.Space p s cache)
    (stk : a.sp = p+4096+1216) : Space a s cache := by
  have pos : sp a = p+4448 := by unfold sp; omega
  have cap := gap.room
  refine ⟨by omega,by omega,?_,?_⟩
  · intro i lo hi
    have := gap.exe
    unfold Inside
    omega
  · intro i lo hi
    have := gap.lib
    have order : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    omega

theorem mapped {a : Caller} {s cache : Nat} (room : Space a s cache)
    (b : Stack) (prior : Process) (i : Nat) (lo : sp a-80 ≤ i) (hi : i < sp a+641) :
    DeployService.place s cache a b (extra a b prior) i = some ⟨b i,3,none⟩ := by
  rw [DeployService.place,PlatformLink.outside _ _ _ (room.lib i lo hi)]
  split
  · rfl
  · simp only [DeployService.base,room.exe i lo hi,↓reduceIte,extra]
    split <;> first | rfl | omega

#print axioms space
#print axioms mapped
end Fastpq.Security.DeployPadReturn
