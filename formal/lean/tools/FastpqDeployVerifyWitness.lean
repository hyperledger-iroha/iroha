import FastpqDeployVerifyImage

/-! A completion witness for the command prefix, dyld programs, validator,
adapter, verifier and SHA update. Insert the new ranges in file order. -/
namespace Fastpq.Security.DeployVerify
open DeployMach (image fileSize)
open DeployReloc (entry updateEntry body update)
open DeployFile (pos encode overlay ordered exactBytes Regions)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 46000
set_option maxHeartbeats 4500000

def insertAt (rs : Regions) (i : Nat) (extra : Regions) :=
  rs.take i ++ extra ++ rs.drop i

private theorem retained {rs : Regions} {i : Nat} {more : Regions} {x : Nat × Bytes} :
    x ∈ rs → x ∈ insertAt rs i more := by
  intro h
  rw [← List.take_append_drop i rs] at h
  simp only [insertAt,List.mem_append] at *
  exact h.imp Or.inl id

private theorem added {rs : Regions} {i : Nat} {more : Regions} {x : Nat × Bytes} :
    x ∈ more → x ∈ insertAt rs i more :=
  fun h => List.mem_append_left _ (List.mem_append_right _ h)

def dataRanges : Regions := literals.map fun r => (pos image.constants r.1,r.2)
def executable : Regions :=
  [(pos image.code updateEntry,encode update),(pos image.code entry,encode body)]

def observations : Regions :=
  insertAt (insertAt (insertAt DeployConsumer.observations 29 (dataRanges.drop 1))
    23 (dataRanges.take 1)) 12 executable

theorem separated : ordered 0 observations = true := by
  rw [DeployFile.increasing_iff,observations,DeployFile.ranges]
  simp only [insertAt,List.map_append,List.map_take,List.map_drop,executable,List.map_cons,
    List.map_nil,DeployFile.width,DeployReloc.sizes.1,DeployReloc.sizes.2,
    DeployConsumer.observations,DeployMachFix.extent]
  decide +kernel

theorem concrete (other : Stack) : check fileSize (overlay other observations) = true := by
  have prior {x : Nat × Bytes} (mem : x ∈ DeployConsumer.observations) : x ∈ observations :=
    retained (retained (retained mem))
  have literal {x : Nat × Bytes} (mem : x ∈ dataRanges) : x ∈ observations := by
    rw [← List.take_append_drop 1 dataRanges] at mem
    rcases List.mem_append.mp mem with h|h
    · exact retained (added h)
    · exact retained (retained (added h))
  simp only [check,DeployConsumer.check,DeployFile.check,contents,Bool.and_eq_true,
    beq_iff_eq,List.all_eq_true]
  refine ⟨⟨⟨⟨⟨trivial,?_⟩,?_⟩,?_⟩,?_⟩,?_⟩
  · rintro ⟨p,b⟩ mem
    exact (exactBytes other separated (prior (DeployConsumer.included mem))).2
  · exact (exactBytes other separated (prior
      (List.mem_append_left _ (List.mem_append_right _ (List.mem_cons_self ..))))).2
  · exact (exactBytes other separated (added (List.mem_cons_of_mem _ (List.mem_cons_self ..)))).2
  · exact (exactBytes other separated (added (List.mem_cons_self ..))).2
  · rintro ⟨p,b⟩ mem
    exact (exactBytes other separated (literal (List.mem_map.mpr ⟨(p,b),mem,rfl⟩))).2

#print axioms separated
#print axioms concrete
end Fastpq.Security.DeployVerify
