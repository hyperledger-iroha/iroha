import FastpqDeployHashImage
import FastpqDeployVerifyWitness

/-! Complete the same disk with both SHA-512 prefixes and the 80 round
constants. Reapplying the prior observations to this disk changes no byte. -/
namespace Fastpq.Security.DeployHash
open DeployMach (image fileSize)
open DeployFile (pos encode overlay ordered exactBytes Regions)
open DeployVerify (insertAt)
open WideStack (Stack get put)
open NoritoProof (Bytes)
set_option maxRecDepth 46000
set_option maxHeartbeats 4500000

def prefixes : Regions :=
  [(pos image.code padEntry,encode pad),(pos image.code compressEntry,encode compress)]

def observations : Regions :=
  insertAt (insertAt DeployVerify.observations 35 [(pos image.constants table,rounds)]) 14 prefixes

theorem separated : ordered 0 observations = true := by
  rw [DeployFile.increasing_iff,observations,DeployFile.ranges]
  simp only [DeployVerify.observations,insertAt,List.map_append,List.map_take,List.map_drop,
    prefixes,DeployVerify.executable,List.map_cons,List.map_nil,DeployFile.width,
    DeployReloc.sizes.1,DeployReloc.sizes.2,lengths.1,lengths.2.1,lengths.2.2.1,
    DeployConsumer.observations,DeployMachFix.extent]
  decide +kernel

private theorem retained {rs : Regions} {i : Nat} {more : Regions} {x : Nat × Bytes} :
    x ∈ rs → x ∈ insertAt rs i more := by
  intro h
  rw [← List.take_append_drop i rs] at h
  simp only [insertAt,List.mem_append] at *
  exact h.imp Or.inl id

private theorem added {rs : Regions} {i : Nat} {more : Regions} {x : Nat × Bytes} :
    x ∈ more → x ∈ insertAt rs i more :=
  fun h => List.mem_append_left _ (List.mem_append_right _ h)

/-- A list of observed subranges can be reinstalled without affecting
the completed disk, independently of the order in which they are read. -/
private theorem reinstall {rs full : Regions} (other : Stack) (ord : ordered 0 full = true)
    (included : ∀ x ∈ rs, x ∈ full) :
    overlay (overlay other full) rs = overlay other full := by
  induction rs with
  | nil => rfl
  | cons x rs ih =>
    obtain ⟨p,b⟩ := x
    rw [overlay,ih (fun y hy => included y (List.mem_cons_of_mem _ hy))]
    have eq := (exactBytes other ord (included (p,b) (List.mem_cons_self ..))).2
    funext i
    by_cases inside : p ≤ i ∧ i < p+b.length
    · have h : i-p < b.length := by omega
      have pos : i-p < (get (overlay other full) p b.length).length := by rw [eq]; exact h
      have read := List.getElem_of_eq eq pos
      simpa only [put,inside.1,↓reduceIte,List.getElem?_eq_getElem h,Option.getD_some,
        WideStack.get,List.getElem_map,List.getElem_range,Nat.add_sub_of_le inside.1] using read.symm
    · exact WideStack.outside _ _ _ _ (by omega)

private theorem completion {full : Regions} (other : Stack) (ord : ordered 0 full = true)
    (prior : ∀ x ∈ DeployVerify.observations, x ∈ full)
    (code : ∀ x ∈ prefixes, x ∈ full)
    (data : (pos image.constants table,rounds) ∈ full) :
    check fileSize (overlay other full) = true := by
  have accepted := DeployVerify.concrete (overlay other full)
  rw [reinstall other ord prior] at accepted
  simp only [check,DeployVerify.contents,Bool.and_eq_true,beq_iff_eq]
  refine ⟨⟨⟨accepted,?_⟩,?_⟩,?_⟩
  · exact (exactBytes other ord (code _ (List.mem_cons_self ..))).2
  · exact (exactBytes other ord (code _ (List.mem_cons_of_mem _ (List.mem_cons_self ..)))).2
  · exact (exactBytes other ord data).2

theorem concrete (other : Stack) : check fileSize (overlay other observations) = true :=
  completion other separated (fun _ hx => retained (retained hx)) (fun _ hx => added hx)
    (retained (added (List.mem_cons_self ..)))

#print axioms separated
#print axioms concrete
end Fastpq.Security.DeployHash
