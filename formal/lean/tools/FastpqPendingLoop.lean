import FastpqPendingAlign

/-! A taken iteration writes the prefetched pair at j and loads the
following pair from the updated memory. i is the end of the region
already written. It may exceed j on the first iteration. -/
namespace Fastpq.Security.PendingCopy.Wide
open IteratorMapping (Process)
open PlatformCPU (State Result limit minus)
open PlatformLink (fetch)
open PendingCopy.Link (Mapped dataAt)
open PlatformMemory (load store)
open ImportMemory (copy)
set_option maxRecDepth 20000
set_option maxHeartbeats 1000000
noncomputable section
variable {allow : Access} {m : Process} {cache : Nat} {s : State}

private theorem again (x n : Nat) (more : x+64 < n) :
    (if (decide (32 ≤ n-x-64) && !decide (n-x-64 = 32)) = true then
      PlatformCPU.branch 0xc8 0x54ffff68 else 0xcc) =
      (if x+32+64 < n then 0xb4 else 0xcc) := by
  rw [show PlatformCPU.branch 0xc8 0x54ffff68 = 0xb4 by decide]
  simp only [Bool.and_eq_true,Bool.not_eq_true',decide_eq_false_iff_not,decide_eq_true_eq]
  split <;> split <;> omega

theorem loop (h : Mapped m cache) (safe : Safe allow s) (j i : Nat)
    (lo : j ≤ i) (hi : i ≤ j+32) (more : j+64 < s.x2) (fuel : Nat) :
    run allow (fetch m cache .copy) s (stage s j i) (fuel+6) =
      run allow (fetch m cache .copy) s (stage s (j+32) (j+32)) fuel := by
  have dst := safe.dst
  have src := safe.src
  have wr := safe.wr j (by omega)
  have rd := safe.rd (j+32) (by omega)
  have put := Bytes.write s.mem s.x0 s.x1 i j (by omega) lo hi
  have read := Bytes.read s.mem s.x0 s.x1 (j+32) (j+32) (by omega)
  rw [show s.x1+(j+32) = s.x1+j+32 by omega] at read rd
  have pc : (stage s j i).pc = 0xb4 := by simp [stage,more]
  rw [tick _ _ _ _ _ 0xad000460 (by rw [pc];exact dataAt h (i:=11) rfl) (by decide)
      (by exact wr),step,Option.bind_some]
  simp only [stage,more,↓reduceIte,Nat.reduceAdd,put]
  rw [tick _ _ _ _ _ 0x91008063 (by exact dataAt h (i:=12) rfl) (by decide) rfl,step,
    Option.bind_some]
  simp only [Nat.reduceAdd,Nat.mod_eq_of_lt (show s.x0+j+32 < limit by omega)]
  rw [tick _ _ _ _ _ 0xac400420 (by exact dataAt h (i:=13) rfl) (by decide) (by exact rd),
    step,Option.bind_some,read]
  rw [tick _ _ _ _ _ 0x91008021 (by exact dataAt h (i:=14) rfl) (by decide) rfl,step,
    Option.bind_some,Nat.mod_eq_of_lt (show s.x1+j+32+32 < limit by omega)]
  rw [tick _ _ _ _ _ 0xf1008042 (by exact dataAt h (i:=15) rfl) (by decide) rfl,step,
    Option.bind_some]
  rw [tick _ _ _ _ _ 0x54ffff68 (by exact dataAt h (i:=16) rfl) (by decide) rfl,step,
    Option.bind_some]
  have left : minus (s.x2-j) 64 = s.x2-j-64 := by
    unfold minus;rw [DeployStrictExit.selected (show 64 ≤ s.x2-j by omega)]
  have eq : minus (s.x2-j-64) 32 = minus (s.x2-(j+32)) 64 := by
    unfold minus;split <;> split <;> omega
  simp only [cmp,sub,cond,Nat.reduceAdd,left]
  erw [again j s.x2 more,eq]
  simp only [show (32 ≤ s.x2-j-64) = (j+32+64 ≤ s.x2) by apply propext;omega,
    show (s.x2-j-64 = 32) = (j+32+64 = s.x2) by apply propext;omega,
    Nat.add_assoc s.x1 j 32,Nat.add_assoc s.x0 j 32]

#print axioms loop
end
end Fastpq.Security.PendingCopy.Wide
