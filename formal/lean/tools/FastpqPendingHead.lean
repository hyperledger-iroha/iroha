import FastpqPendingCPU
import FastpqPendingLink

/-! Both overlap tests read the true unsigned difference. The first
length comparison selects the wide path and the second skips the very
large copy at offset 44. -/
namespace Fastpq.Security.PendingCopy.Wide
open IteratorMapping (Process)
open PlatformCPU (State Result limit minus)
open PlatformLink (fetch copyHeadAt)
open PendingCopy.Link (Mapped chooseAt)
set_option maxRecDepth 20000
set_option maxHeartbeats 1100000
noncomputable section
variable {allow : Access} {m : Process} {cache : Nat} {s : State}

local macro "headAt " h:ident i:num w:num : tactic => `(tactic| (
  rw [tick _ _ _ _ _ $w (by exact copyHeadAt ($h).base (i:=$i) (by rfl)) (by decide) rfl,
    step,Option.bind_some]
  try simp only [cmp,cond,Nat.reduceAdd]))

local macro "pickAt " h:ident i:num w:num : tactic => `(tactic| (
  rw [tick _ _ _ _ _ $w (by exact chooseAt $h (i:=$i) (by rfl)) (by decide) rfl,
    step,Option.bind_some]
  try simp only [cmp,cond,Nat.reduceAdd]))

def vector (s : State) : Reg :=
  ⟨0x88,s.x1,s.x2,s.x0,minus s.x1 s.x0,0,s.q0,0,false,false,s.mem⟩

theorem forward (h : Mapped m cache) (safe : Safe allow s) (pos : s.pc = 0) (fuel : Nat) :
    run allow (fetch m cache .copy) s (start s) (fuel+11) =
    run allow (fetch m cache .copy) s (vector s) fuel := by
  have src := safe.src
  have dst := safe.dst
  have lo := safe.lo
  have hi := safe.hi
  have go := PlatformCPU.disjoint (d:=s.x0) (p:=s.x1) (n:=s.x2) (by omega) (.inl src)
  have rev := PlatformCPU.disjoint (d:=s.x1) (p:=s.x0) (n:=s.x2) (by omega) (.inr src)
  have big : ¬16384 ≤ s.x2 := by omega
  have ne : s.x2 ≠ 16384 := by omega
  unfold start
  rw [pos]
  headAt h 0 0xcb010003
  headAt h 1 0xeb02007f
  headAt h 2 0x54000e43
  simp only [go,decide_true,Bool.not_true,Bool.false_eq_true,↓reduceIte]
  headAt h 3 0xaa0003e3
  headAt h 4 0xf101005f
  headAt h 5 0x54000cc3
  simp only [lo,decide_true,Bool.not_true,Bool.false_eq_true,↓reduceIte]
  pickAt h 0 0xcb000024
  pickAt h 1 0xeb02009f
  pickAt h 2 0x54000623
  simp only [rev,decide_true,Bool.not_true,Bool.false_eq_true,↓reduceIte]
  pickAt h 3 0xf140105f
  pickAt h 4 0x54000303
  simp only [big,ne,decide_false,Bool.not_false,↓reduceIte]
  rfl

#print axioms forward
end
end Fastpq.Security.PendingCopy.Wide
