import FastpqDeployConsumerResume

/-! The reference Mach-O loader folds the full pointer schedule before
each read. Restrict evaluation to the range the writes can reach. The
equality below is on the whole memory function, including bind targets. -/
namespace Fastpq.Security.DeployVerify
open WideStack (Stack)
open DeployMachFix (plan Plan Resolver fixed pinned trace write applyPlan safe fits scanned)
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

private theorem beyond {p : Plan} (ok : plan = some p) (slide : Nat) (m : Stack)
    (resolve : Resolver) {xs : List Nat} (allowed : ∀ x ∈ xs, x ∈ p.targets)
    (i : Nat) (hi : slide+0x117ee0000 ≤ i) : trace slide m resolve xs i = m i := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    have atX := safe ok (allowed x (List.mem_cons_self ..))
    have rest : ∀ y ∈ xs, y ∈ p.targets :=
      fun y hy => allowed y (List.mem_cons_of_mem _ hy)
    change trace slide (write slide resolve m x) resolve xs i = _
    rw [ih _ rest]
    unfold fits at atX
    exact WideStack.outside _ _ _ i (.inr (by rw [CompactFields.width];omega))

def relocated (slide : Nat) (m : Stack) (resolve : Resolver) : Stack := fun i =>
  if slide+0x117980000 ≤ i ∧ i < slide+0x117ee0000 then fixed slide m resolve i else m i

theorem relocated_eq (slide : Nat) (m : Stack) (resolve : Resolver) :
    relocated slide m resolve = fixed slide m resolve := by
  funext i
  unfold relocated
  split
  · rfl
  · rename_i gap
    by_cases first : i < slide+0x117980000
    · exact (DeployMachFix.text slide m resolve i first).symm
    have hi : slide+0x117ee0000 ≤ i := by omega
    have eq : plan.get (by rw [scanned];rfl) = pinned := Option.get_of_eq_some _ scanned
    have l : ∀ x ∈ pinned.later, x ∈ pinned.targets :=
      fun x hx => List.mem_append_right _ (List.mem_append_right _ hx)
    have b : ∀ x ∈ pinned.binds, x ∈ pinned.targets :=
      fun x hx => List.mem_append_right _ (List.mem_append_left _ hx)
    have r : ∀ x ∈ pinned.rebases, x ∈ pinned.targets :=
      fun x hx => List.mem_append_left _ hx
    rw [fixed,eq,applyPlan,beyond scanned _ _ _ l i hi,beyond scanned _ _ _ b i hi,
      beyond scanned _ _ _ r i hi]

def load (n : Nat) (disk : Stack) (slide : Nat) (m : Stack) (resolve : Resolver) :=
  if DeployFile.check n disk then
    (DeployMach.parse (DeployFile.prefixBytes disk)).map fun i =>
      relocated slide (DeployFile.place disk slide i m) resolve
  else none

theorem load_eq (n : Nat) (disk : Stack) (slide : Nat) (m : Stack) (resolve : Resolver) :
    load n disk slide m resolve = DeployFile.load n disk slide m resolve := by
  simp only [load,DeployFile.load,DeployFile.launch,relocated_eq]

#print axioms relocated_eq
#print axioms load_eq
end Fastpq.Security.DeployVerify
