import FastpqDeployBindCode

/-! Complete the disk for the branch islands, stubs, helpers and initial
pointers alongside the SHA-512 and verifier observations. Preserve every
byte previously required by the image check. -/
namespace Fastpq.Security.DeployBind
open DeployFile (Regions ordered overlay exactBytes)
open DeployVerify (insertAt)
open WideStack (Stack get put)
open NoritoProof (Bytes)
set_option maxRecDepth 46000
set_option maxHeartbeats 4500000

/-- Insert in descending index order. The first two islands precede
the validator tail. The second pair and stubs follow the adapter.
The two pointers lie between the constants and the dyld streams. -/
def observations : Regions :=
  insertAt (insertAt (insertAt DeployHash.observations 46 pointers)
    26 (low.drop 2 ++ high)) 16 (low.take 2)

theorem separated : ordered 0 observations = true := by
  rw [DeployFile.increasing_iff,observations,DeployFile.ranges]
  simp only [DeployHash.observations,DeployHash.prefixes,DeployVerify.observations,
    insertAt,List.map_append,List.map_take,List.map_drop,DeployVerify.executable,
    List.map_cons,List.map_nil,DeployFile.width,DeployReloc.sizes.1,DeployReloc.sizes.2,
    DeployHash.lengths.1,DeployHash.lengths.2.1,DeployHash.lengths.2.2.1,
    DeployConsumer.observations,DeployMachFix.extent]
  decide +kernel

private theorem inserted {x : Nat × Bytes} {rs more : Regions} {n : Nat} :
    x ∈ insertAt rs n more ↔ x ∈ rs ∨ x ∈ more := by
  have split : x ∈ rs ↔ x ∈ rs.take n ∨ x ∈ rs.drop n := by
    rw [← List.mem_append,List.take_append_drop]
  rw [split]
  simp only [insertAt,List.mem_append,or_left_comm,or_comm]

private theorem included (x : Nat × Bytes) :
    x ∈ observations ↔ x ∈ DeployHash.observations ∨ x ∈ extra := by
  rw [observations,inserted,inserted,inserted,extra]
  conv => rhs; rw [← List.take_append_drop 2 low]
  simp only [List.mem_append,or_assoc,or_left_comm,or_comm]

private theorem fixed (disk : Stack) (rs : Regions)
    (h : ∀ x ∈ rs, get disk x.1 x.2.length = x.2) : overlay disk rs = disk := by
  induction rs with
  | nil => rfl
  | cons x rs ih =>
    obtain ⟨p,b⟩ := x
    have same : get disk p b.length = b := h _ (List.mem_cons_self ..)
    rw [overlay,ih (fun y hy => h y (List.mem_cons_of_mem _ hy))]
    funext i
    by_cases hit : p ≤ i ∧ i < p+b.length
    · rw [← same,put,DeployStrictExit.selected hit.1,WideStack.get,List.getElem?_map,List.getElem?_range (by omega),
        Option.map_some,Option.getD_some,Nat.add_sub_of_le hit.1]
    · exact WideStack.outside _ _ _ _ (by omega)

theorem concrete (other : Stack) :
    check DeployMach.fileSize (overlay other observations) = true := by
  have prior := DeployHash.concrete (overlay other observations)
  have keep : ∀ x ∈ DeployHash.observations,
      get (overlay other observations) x.1 x.2.length = x.2 := by
    rintro ⟨p,b⟩ h
    exact (exactBytes other separated ((included _).mpr (.inl h))).2
  rw [fixed _ _ keep] at prior
  refine Bool.and_eq_true_iff.mpr ⟨prior,List.all_eq_true.mpr ?_⟩
  rintro ⟨p,b⟩ h
  exact beq_iff_eq.mpr (exactBytes other separated ((included _).mpr (.inr h))).2

#print axioms separated
#print axioms concrete
end Fastpq.Security.DeployBind
