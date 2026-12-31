import FastpqDeployFileBytes
import FastpqDeployMachStreams

/-! A single disk must supply the command prefix, dyld programs, words
and literals. Its unrelated bytes can vary. The complete check can be
run directly on a file, and an overlay provides witnesses for the
sparse representation without a premise about successful loading. -/
namespace Fastpq.Security.DeployFile
open DeployMachFix (streams)
open DeployMach (fileSize)
open WideStack (Stack get)
set_option maxRecDepth 32000
set_option maxHeartbeats 1500000

def slices : Regions := records ++ streams

def check (size : Nat) (disk : Stack) : Bool :=
  size == fileSize && slices.all fun (p,b) => get disk p b.length == b

def ranges (rs : Regions) := rs.map (fun r => (r.1,r.2.length))
def increasing : Nat → List (Nat × Nat) → Bool
  | _,[] => true
  | n,(p,len)::rs => decide (n ≤ p ∧ p+len ≤ fileSize) && increasing (p+len) rs

theorem increasing_iff (rs : Regions) (n : Nat) :
    ordered n rs = increasing n (ranges rs) := by
  induction rs generalizing n with
  | nil => rfl
  | cons a t ih =>
    rcases a with ⟨p,b⟩
    rw [ordered,ih]
    rfl

theorem disjoint : ordered 0 slices = true := by
  rw [increasing_iff,slices,ranges,List.map_append,DeployMachFix.extent]
  decide

theorem completion (other : Stack) : check fileSize (overlay other slices) = true := by
  refine Bool.and_eq_true_iff.mpr ⟨beq_iff_eq.mpr rfl,List.all_eq_true.mpr ?_⟩
  rintro ⟨p,b⟩ h
  exact beq_iff_eq.mpr (exactBytes other disjoint h).2

theorem observed {disk : Stack} {size : Nat} (ok : check size disk = true) :
    size = fileSize ∧ matchesFile disk = true ∧
      ∀ r ∈ streams, get disk r.1 r.2.length = r.2 := by
  unfold check slices at ok
  rw [List.all_append] at ok
  obtain ⟨hs,h⟩ := Bool.and_eq_true_iff.mp ok
  obtain ⟨h₁,h₂⟩ := Bool.and_eq_true_iff.mp h
  refine ⟨eq_of_beq hs,h₁,?_⟩
  rintro ⟨p,b⟩ r
  exact eq_of_beq (List.all_eq_true.mp h₂ _ r)

#print axioms increasing_iff
#print axioms disjoint
#print axioms completion
#print axioms observed
end Fastpq.Security.DeployFile
