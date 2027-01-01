import FastpqPendingLoop

/-! Undo the unsigned remainder and issue the final overlapping pair.
The source is loaded before either final store. The two writes complete
exactly n bytes for every alignment. -/
namespace Fastpq.Security.PendingCopy.Wide
open IteratorMapping (Process)
open PlatformCPU (State Result limit minus)
open PlatformLink (fetch)
open PendingCopy.Link (Mapped dataAt)
open PlatformMemory (load store)
open ImportMemory (copy)
set_option maxRecDepth 22000
set_option maxHeartbeats 1150000
noncomputable section
variable {allow : Access} {m : Process} {cache : Nat} {s : State}

def result (s : State) : Result := ⟨s.lr,s.sp,s.x0,copy s.mem s.x0 s.x1 s.x2⟩

theorem lastOffset (x n j : Nat) (low : 64 ≤ n) (top : j ≤ n) (fits : x+n < limit) :
    (x+j+32+minus (n-j) 64)%limit = x+(n-32) ∧
    (x+j+minus (n-j) 64)%limit+32 = x+(n-32) := by
  unfold minus limit
  unfold limit at fits
  split <;> omega

theorem tail (h : Mapped m cache) (safe : Safe allow s) (j i : Nat)
    (lo : j ≤ i) (hi : i ≤ j+32) (valid : j+32 ≤ s.x2) (stop : ¬j+64 < s.x2) (fuel : Nat) :
    run allow (fetch m cache .copy) s (stage s j i) (fuel+6) = some (result s) := by
  have low := safe.lo
  have dst := safe.dst
  have src := safe.src
  have wr := safe.wr j valid
  have endRd := safe.rd (s.x2-32) (by omega)
  have endWr := safe.wr (s.x2-32) (by omega)
  have put := Bytes.write s.mem s.x0 s.x1 i j (by omega) lo hi
  have read := Bytes.read s.mem s.x0 s.x1 i (s.x2-32) (by omega)
  have last := Bytes.write s.mem s.x0 s.x1 (j+32) (s.x2-32) (by omega) (by omega) (by omega)
  rw [show s.x2-32+32 = s.x2 by omega] at last
  have xf := (lastOffset s.x1 s.x2 j low (by omega) (by omega)).1
  have xd := (lastOffset s.x0 s.x2 j low (by omega) dst).2
  have dest : ((s.x0+j+minus (s.x2-j) 64)%limit+32)%limit = s.x0+(s.x2-32) := by
    rw [xd,Nat.mod_eq_of_lt (by omega)]
  have pc : (stage s j i).pc = 0xcc := by simp [stage,stop]
  rw [tick _ _ _ _ _ 0x8b020021 (by rw [pc];exact dataAt h (i:=17) rfl) (by decide) rfl,
    step,Option.bind_some]
  simp only [stage,stop,↓reduceIte,xf,Nat.reduceAdd]
  rw [tick _ _ _ _ _ 0xac400c22 (by exact dataAt h (i:=18) rfl) (by decide) (by exact endRd),
    step,Option.bind_some,read]
  rw [tick _ _ _ _ _ 0xad000460 (by exact dataAt h (i:=19) rfl) (by decide) (by exact wr),
    step,Option.bind_some,put]
  rw [tick _ _ _ _ _ 0x8b020063 (by exact dataAt h (i:=20) rfl) (by decide) rfl,
    step,Option.bind_some]
  simp only [Nat.reduceAdd]
  have perm : allow true (((s.x0+j+minus (s.x2-j) 64)%limit+32)%limit) 32 = true := by
    rw [dest];exact endWr
  rw [tick _ _ _ _ _ 0xad010c62 (by exact dataAt h (i:=21) rfl) (by decide) (by exact perm),
    step,Option.bind_some,dest,last]
  exact returned _ _ _ _ _ (dataAt h (i:=22) rfl)

#print axioms lastOffset
#print axioms tail
end
end Fastpq.Security.PendingCopy.Wide
