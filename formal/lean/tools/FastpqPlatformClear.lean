import FastpqPlatformBus
import FastpqPlatformLink

/-! The short bzero path first writes full words, then single bytes.
Each permitted store updates the same memory and post-increments X3. The final
ADDS recovers the byte count from the wrapping subtraction. -/
namespace Fastpq.Security.PlatformClear
open PlatformCPU (State Result limit step minus branch)
open PlatformBus (run tick ret)
open PlatformLink (Mapped fetch zeroHeadAt zeroTailAt)
open ImportMemory (zero)
set_option maxRecDepth 16384
set_option maxHeartbeats 350000

private def loopPC (n : Nat) := if n = 0 then 0x130 else 0x124

private def stage (s : State) (i n pc : Nat) (c z : Bool) : State :=
  {s with pc, x1 := 0, x2 := n, x3 := s.x0+i, q0 := 0, c, z, mem := zero s.mem s.x0 i}

private def done (s : State) (n : Nat) : Result := ⟨s.lr,s.sp,s.x0,zero s.mem s.x0 n⟩

variable {m : IteratorMapping.Process} {cache : Nat} {allow : Bool → Nat → Nat → Bool}

private theorem bytes (h : Mapped m cache) (s : State) (i n : Nat) (c z : Bool)
    (fuel : Nat) (fit : s.x0+(i+n) < limit) (budget : 3*n+1 ≤ fuel)
    (wr : ∀ j k, j+k ≤ i+n → (k = 1 ∨ k = 8) → allow true (s.x0+j) k = true) :
    run allow (fetch m cache .zero) (stage s i n (loopPC n) c z) fuel =
      some (done s (i+n)) := by
  induction n generalizing i c z fuel with
  | zero =>
    obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+1 := ⟨fuel-1,by omega⟩
    rw [ret _ _ _ _ (zeroTailAt h (i := 8) (by rfl))]
    rfl
  | succ n ih =>
    obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+3 := ⟨fuel-3,by omega⟩
    have store := wr i 1 (by omega) (.inl rfl)
    rw [tick _ _ _ _ 0x38001461 (zeroTailAt h (i := 5) (by rfl)) (by decide) (by exact store),step,Option.bind_some]
    rw [tick _ _ _ _ 0xf1000442 (zeroTailAt h (i := 6) (by rfl)) (by decide) rfl,step,Option.bind_some]
    rw [tick _ _ _ _ 0x54ffffc1 (zeroTailAt h (i := 7) (by rfl)) (by decide) rfl,step,Option.bind_some]
    have inc : (s.x0+i+1)%limit = s.x0+(i+1) := by rw [PlatformCPU.inc (by omega),Nat.add_assoc]
    have pc : (if !decide (n+1 = 1) then branch 0x12c 0x54ffffc1 else 0x12c+4)
        = loopPC n := by cases n <;> rfl
    simp only [stage,loopPC,Nat.succ_ne_zero,↓reduceIte,PlatformCPU.cond,PlatformCPU.sub,
      PlatformCPU.cmp,PlatformCPU.postStore,Nat.reduceAdd,pc,inc,PlatformMemory.zeroChunk]
    rw [show i+n.succ = i+1+n by omega] at wr ⊢
    exact ih (i+1) _ _ fuel (by omega) (by omega) wr

private theorem remainder (h : Mapped m cache) (s : State) (i n : Nat) (c z : Bool)
    (fuel : Nat) (fit : s.x0+(i+n) < limit) (small : n < 8) (budget : 26 ≤ fuel)
    (wr : ∀ j k, j+k ≤ i+n → (k = 1 ∨ k = 8) → allow true (s.x0+j) k = true) :
    run allow (fetch m cache .zero) (stage s i n 0x114 c z) fuel =
      some (done s (i+n)) := by
  obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+4 := ⟨fuel-4,by omega⟩
  rw [tick _ _ _ _ 0xf1002042 (zeroTailAt h (i := 1) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0x54ffffc2 (zeroTailAt h (i := 2) (by rfl)) (by decide) rfl,step,Option.bind_some]
  simp only [stage,PlatformCPU.cond,PlatformCPU.sub,PlatformCPU.cmp,Nat.reduceAdd,
    show ¬8 ≤ n by omega,decide_false,Bool.false_eq_true,↓reduceIte]
  rw [tick _ _ _ _ 0xb1002042 (zeroTailAt h (i := 3) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0x54000080 (zeroTailAt h (i := 4) (by rfl)) (by decide) rfl,step,Option.bind_some]
  have pc : (if decide (n = 0) then branch 0x120 0x54000080 else 0x120+4)
      = loopPC n := by cases n <;> rfl
  simp only [PlatformCPU.cond,PlatformCPU.plus,PlatformCPU.restore small,Nat.reduceAdd,pc]
  exact bytes h s i n _ _ fuel fit (by omega) wr

private theorem words (h : Mapped m cache) (s : State) (i n : Nat) (c z : Bool)
    (fuel : Nat) (fit : s.x0+(i+n) < limit) (budget : 3*(n/8)+26 ≤ fuel)
    (wr : ∀ j k, j+k ≤ i+n → (k = 1 ∨ k = 8) → allow true (s.x0+j) k = true) :
    run allow (fetch m cache .zero) (stage s i n 0x114 c z) fuel =
      some (done s (i+n)) := by
  generalize eq : n/8 = k at budget
  induction k generalizing i n c z fuel with
  | zero => exact remainder h s i n c z fuel fit (by omega) (by omega) wr
  | succ k ih =>
    obtain ⟨fuel,rfl⟩ : ∃ j, fuel = j+3 := ⟨fuel-3,by omega⟩
    rw [tick _ _ _ _ 0xf1002042 (zeroTailAt h (i := 1) (by rfl)) (by decide) rfl,step,Option.bind_some]
    rw [tick _ _ _ _ 0x54ffffc2 (zeroTailAt h (i := 2) (by rfl)) (by decide) rfl,step,Option.bind_some]
    have dec : 8 ≤ n := by omega
    simp only [stage,PlatformCPU.cond,PlatformCPU.sub,PlatformCPU.cmp,Nat.reduceAdd,
      dec,decide_true,↓reduceIte]
    have store := wr i 8 (by omega) (.inr rfl)
    rw [tick _ _ _ _ 0xf8008461 (zeroTailAt h (i := 0) (by rfl)) (by decide) (by exact store),step,Option.bind_some]
    have inc : (s.x0+i+8)%limit = s.x0+(i+8) := by rw [PlatformCPU.inc (by omega),Nat.add_assoc]
    simp only [PlatformCPU.postStore,inc,PlatformMemory.zeroChunk,minus,dec,↓reduceIte]
    rw [show i+n = i+8+(n-8) by omega] at wr ⊢
    exact ih (i+8) (n-8) _ _ fuel (by omega) wr (by omega) (by omega)

/-- At most seven full stores, seven trailing bytes and the entry,
remainder and return instructions fit within 64 steps. -/
theorem checked (allow : Bool → Nat → Nat → Bool) (h : Mapped m cache) (s : State) (start : s.pc = 0)
    (len : s.x1 < 64) (fit : s.x0+s.x1 < limit) {fuel : Nat} (enough : 64 ≤ fuel)
    (wr : ∀ i n, i+n ≤ s.x1 → (n = 1 ∨ n = 8) → allow true (s.x0+i) n = true) :
    run allow (fetch m cache .zero) s fuel =
      some ⟨s.lr,s.sp,s.x0,zero s.mem s.x0 s.x1⟩ := by
  obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+6 := ⟨fuel-6,by omega⟩
  rw [tick _ _ _ _ 0xaa0103e2 (by rw [start];exact zeroHeadAt h (i := 0) (by rfl))
    (by decide) rfl,step,Option.bind_some]
  simp only [start,Nat.zero_add]
  rw [tick _ _ _ _ 0x6e201c00 (zeroHeadAt h (i := 1) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0xca010021 (zeroHeadAt h (i := 2) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0xaa0003e3 (zeroHeadAt h (i := 3) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0xf101005f (zeroHeadAt h (i := 4) (by rfl)) (by decide) rfl,step,Option.bind_some]
  rw [tick _ _ _ _ 0x54000803 (zeroHeadAt h (i := 5) (by rfl)) (by decide) rfl,step,Option.bind_some]
  simp only [PlatformCPU.cond,PlatformCPU.cmp,show ¬64 ≤ s.x1 by omega,decide_false,
    Bool.not_false,↓reduceIte]
  have go := words (allow := allow) h s 0 s.x1 false (decide (s.x1 = 64)) fuel (by omega) (by omega)
    (by rw [Nat.zero_add]; exact wr)
  rw [Nat.zero_add] at go
  exact go

theorem short (h : Mapped m cache) (s : State) (start : s.pc = 0)
    (len : s.x1 < 64) (fit : s.x0+s.x1 < limit) {fuel : Nat} (enough : 64 ≤ fuel) :
    PlatformCPU.run (fetch m cache .zero) s fuel =
      some ⟨s.lr,s.sp,s.x0,zero s.mem s.x0 s.x1⟩ := by
  exact PlatformBus.erase _ _ _ _ (checked (fun _ _ _ => true) h s start len fit enough
    (fun _ _ _ _ => rfl))

theorem cleared (h : Mapped m cache) (s : State) (start : s.pc = 0) (len : s.x1 = 15)
    (fit : s.x0+15 < limit) :
    PlatformCPU.run (fetch m cache .zero) s 64 = some ⟨s.lr,s.sp,s.x0,zero s.mem s.x0 15⟩ := by
  have result := short h s start (by omega) (by omega) (Nat.le_refl 64)
  rw [len] at result
  exact result

end Fastpq.Security.PlatformClear
