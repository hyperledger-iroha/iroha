import FastpqDeployFileLayout

/-! Recognize the sparse file and exhibit a completion for every choice
of unobserved bytes, independently of the memory and validator. -/
namespace Fastpq.Security.DeployFile
open NoritoProof (Bytes)
open WideStack (Stack get put)
set_option maxRecDepth 16000
set_option maxHeartbeats 550000

def overlay (other : Stack) : Regions → Stack
  | [] => other
  | (p,b)::rest => put (overlay other rest) p b

theorem exactBytes {lo p : Nat} {rs : Regions} {b : Bytes} (other : Stack)
    (h : ordered lo rs = true) (r : (p,b) ∈ rs) :
    lo ≤ p ∧ get (overlay other rs) p b.length = b := by
  induction rs generalizing lo with
  | nil => contradiction
  | cons a t ih =>
    obtain ⟨q,c⟩ := a
    obtain ⟨h₁,h₂⟩ := Bool.and_eq_true_iff.mp h
    have bound := (of_decide_eq_true h₁).1
    rw [overlay]
    rcases List.mem_cons.mp r with e | ht
    · cases e; exact ⟨bound,WideStack.readBack ..⟩
    · obtain ⟨gap,eq⟩ := ih h₂ ht
      refine ⟨by omega,Eq.trans ?_ eq⟩
      apply List.map_congr_left
      intro i _
      exact WideStack.outside _ _ _ _ (by omega)

def matchesFile (disk : Stack) : Bool :=
  records.all fun (p,b) => get disk p b.length == b

theorem retained {disk : Stack} (h : matchesFile disk = true) {p : Nat} {b : Bytes}
    (r : (p,b) ∈ records) : get disk p b.length = b :=
  eq_of_beq (List.all_eq_true.mp h _ r)

theorem realizes (other : Stack) : matchesFile (overlay other records) = true := by
  apply List.all_eq_true.mpr
  rintro ⟨p,b⟩ h
  exact beq_iff_eq.mpr (exactBytes other separated h).2

#print axioms exactBytes
#print axioms retained
#print axioms realizes
end Fastpq.Security.DeployFile
