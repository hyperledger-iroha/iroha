import FastpqDeployPadReturnSpace

/-! Write a byte interval in the mapped padding frame. The caller
checks write permissions before committing the patch. Each cell keeps
its permissions and file offset, and unmapped addresses stay unmapped. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open NoritoProof (Bytes)
open WideStack (sp)
open PlatformProcess (allow bytes permit)
open DeployService (Resident)

def patch (m : Process) (p : Nat) (v : Bytes) : Process := fun i =>
  if p ≤ i ∧ i < p+v.length then
    (m i).map fun c => {c with value := WideStack.put (bytes m) p v i}
  else m i

theorem patch_allow (m : Process) (p : Nat) (v : Bytes) :
    allow (patch m p v) = allow m := by
  funext write addr n
  have same (i : Nat) :
      (((patch m p v) i).map (permit write)).getD false =
      ((m i).map (permit write)).getD false := by
    rw [patch]
    split
    · cases m i <;> rfl
    · rfl
  simp only [allow,same]

theorem patch_read {m : Process} {p : Nat} {v : Bytes}
    (wr : allow m true p v.length = true) :
    WideStack.get (bytes (patch m p v)) p v.length = v := by
  refine Eq.trans ?_ (WideStack.readBack (bytes m) p v)
  unfold WideStack.get
  apply List.map_congr_left
  intro i hi
  have lt := List.mem_range.mp hi
  obtain ⟨c,hit,_⟩ := (PlatformProcess.allow_iff.mp wr).2 i lt
  rw [bytes,patch]
  split
  · rw [hit]; rfl
  · omega

theorem patch_away (m : Process) (p : Nat) (v : Bytes) (q n : Nat)
    (apart : q+n ≤ p ∨ p+v.length ≤ q) :
    WideStack.get (bytes (patch m p v)) q n = WideStack.get (bytes m) q n := by
  unfold WideStack.get
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  rw [bytes,patch]
  split <;> first | rfl | omega

theorem patch_live {a s cache b m d} (space : Space a s cache)
    (h : Resident a s cache b m d) (p : Nat) (v : Bytes)
    (lo : sp a-1696 ≤ p) (hi : p+v.length ≤ sp a+641) :
    Resident a s cache b (patch m p v) (WideStack.put d p v) := by
  refine ⟨PlatformLink.retained h.host ?_,?_,?_⟩
  · intro i c low high _ _
    rw [patch]
    split
    case isFalse => rfl
    have := space.lib i (by omega) (by omega)
    omega
  · intro i image
    rw [patch]
    split
    case isFalse => exact h.image i image
    exfalso
    exact space.exe i (by omega) (by omega) image
  · intro i live
    have same : bytes m i = d i := PlatformProcess.bytes_at (h.stored i live)
    rw [patch,h.stored i live]
    split
    · simp only [WideStack.put,same,Option.map_some]
    · rw [WideStack.outside d p v i (by omega)]

#print axioms patch_allow
#print axioms patch_read
#print axioms patch_away
#print axioms patch_live
end Fastpq.Security.DeployPadReturn
