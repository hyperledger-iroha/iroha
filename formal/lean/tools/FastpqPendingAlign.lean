import FastpqPendingHead
import FastpqPendingMemory

/-! The first vector store covers the first 32 bytes. A second pair
has already been loaded at the alignment gap. The unsigned length
register may wrap on SUBS. The C and Z flags select the next PC. -/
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

def stage (s : State) (j i : Nat) : Reg :=
  ⟨if j+64 < s.x2 then 0xb4 else 0xcc, s.x1+j+32, minus (s.x2-j) 64, s.x0+j,
    minus s.x1 s.x0, gap s.x0, load s.mem (s.x1+j) 32, load s.mem s.x1 32,
    decide (j+64 ≤ s.x2),decide (j+64 = s.x2),copy s.mem s.x0 s.x1 i⟩

local macro "nextAt " h:ident i:num w:num : tactic => `(tactic| (
  rw [tick _ _ _ _ _ $w (by exact dataAt $h (i:=$i) rfl) (by decide) rfl,step,Option.bind_some]
  try simp only [Nat.reduceAdd]))

private theorem choose (x n : Nat) :
    (if (!decide (64 ≤ n-x) || decide (n-x = 64)) = true then
      PlatformCPU.branch 0xb0 0x540000e9 else 0xb4) =
      (if x+64 < n then 0xb4 else 0xcc) := by
  rw [show PlatformCPU.branch 0xb0 0x540000e9 = 0xcc by decide]
  simp only [Bool.or_eq_true,Bool.not_eq_true',decide_eq_false_iff_not,decide_eq_true_eq]
  split <;> split <;> omega

theorem aligned (h : Mapped m cache) (safe : Safe allow s) (fuel : Nat) :
    run allow (fetch m cache .copy) s (vector s) (fuel+11) =
      run allow (fetch m cache .copy) s (stage s (gap s.x0) 32) fuel := by
  obtain ⟨pos,width,align⟩ := distance s.x0
  have lo := safe.lo
  have src := safe.src
  have dst := safe.dst
  have rd := safe.rd 0 (by omega)
  have wr := safe.wr 0 (by omega)
  rw [Nat.add_zero] at rd wr
  have next := safe.rd (gap s.x0) (by omega)
  have off : minus ((s.x0+32)/32*32) s.x0 = gap s.x0 := by
    rw [← align]
    simp [minus]
  have first : store s.mem s.x0 32 (load s.mem s.x1 32) = copy s.mem s.x0 s.x1 32 :=
    Bytes.write s.mem s.x0 s.x1 0 0 (by omega) (by decide) (by decide)
  unfold vector
  nextAt h 0 0x91008063
  rw [Nat.mod_eq_of_lt (show s.x0+32 < limit by omega)]
  nextAt h 1 0x927be863
  rw [tick _ _ _ _ _ 0xac400c22 (by exact dataAt h (i:=2) rfl) (by decide) (by exact rd),
    step,Option.bind_some]
  nextAt h 3 0xcb000065
  rw [off]
  nextAt h 4 0x8b050021
  rw [Nat.mod_eq_of_lt (show s.x1+gap s.x0 < limit by omega)]
  rw [tick _ _ _ _ _ 0xac400420 (by exact dataAt h (i:=5) rfl) (by decide) (by exact next),
    step,Option.bind_some]
  nextAt h 6 0x91008021
  rw [Nat.mod_eq_of_lt (show s.x1+gap s.x0+32 < limit by omega)]
  nextAt h 7 0xcb050042
  have delta : minus s.x2 (gap s.x0) = s.x2-gap s.x0 := by
    unfold minus;rw [DeployStrictExit.selected (show gap s.x0 ≤ s.x2 by omega)]
  rw [delta]
  rw [tick _ _ _ _ _ 0xad000c02 (by exact dataAt h (i:=8) rfl) (by decide) (by exact wr),
    step,Option.bind_some,first]
  nextAt h 9 0xf1010042
  nextAt h 10 0x540000e9
  simp only [sub,cmp,cond,Nat.reduceAdd]
  erw [choose (gap s.x0) s.x2,← align]
  simp only [show (64 ≤ s.x2-gap s.x0) = (gap s.x0+64 ≤ s.x2) by apply propext;omega,
    show (s.x2-gap s.x0 = 64) = (gap s.x0+64 = s.x2) by apply propext;omega]
  rfl

#print axioms aligned
end
end Fastpq.Security.PendingCopy.Wide
