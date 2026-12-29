import FastpqPlatformBus
import FastpqPlatformLink

/-! Execute the platform memmove entry selected by the memcpy re-export.
For disjoint spans shorter than 64 bytes the modular overlap comparison
takes the forward path. The word loop leaves a wrapped remainder, which
ADDS repairs before the byte loop. Every load and store must pass the
access predicate at its actual address and width. -/
namespace Fastpq.Security.PlatformCopy
open IteratorMapping (Process)
open PlatformCPU (State Result minus step limit cmp cond plus sub
  postLoad postStore branch)
open PlatformBus (run tick ret)
open PlatformLink (fetch Mapped copyHeadAt copyTailAt)
open ImportMemory (Memory copy)
open PlatformMemory (load store copyChunk)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000
noncomputable section
variable {m : Process} {cache : Nat} {allow : Bool → Nat → Nat → Bool}

local macro "headAt " h:ident i:num w:num : tactic => `(tactic| (
  rw [tick _ _ _ _ $w (by exact copyHeadAt $h (i := $i) (by rfl)) (by decide) rfl,step,Option.bind_some]
  try simp only [cmp,PlatformCPU.cond,Nat.reduceAdd]))

private theorem headRun (h : Mapped m cache) (s : State)
    (short : s.x2 < 64) (fit : s.x1+s.x2 ≤ limit)
    (sep : s.x1+s.x2 ≤ s.x0 ∨ s.x0+s.x2 ≤ s.x1) (n : Nat) :
    run allow (fetch m cache .copy) {s with pc := 0} (n+6) =
    run allow (fetch m cache .copy) {s with pc := 0x1ac, x3 := s.x0, c := false, z := false} n := by
  have go := PlatformCPU.disjoint fit sep
  headAt h 0 0xcb010003
  headAt h 1 0xeb02007f
  headAt h 2 0x54000e43
  simp only [go,decide_true,Bool.not_true,Bool.false_eq_true,↓reduceIte]
  headAt h 3 0xaa0003e3
  headAt h 4 0xf101005f
  headAt h 5 0x54000cc3
  simp only [Nat.not_le.mpr short,Nat.ne_of_lt short,decide_false,Bool.not_false,↓reduceIte]
  rfl

private def loopPC (n : Nat) := if n = 0 then 0x1cc else 0x1bc

private def stage (s : State) (i n pc x : Nat) (c z : Bool) : State :=
  {s with pc, x1 := (s.x1+i)%limit, x2 := n, x3 := s.x0+i, x6 := x, c, z, mem := copy s.mem s.x0 s.x1 i}

private def done (s : State) (n : Nat) : Result :=
  ⟨s.lr,s.sp,s.x0,copy s.mem s.x0 s.x1 n⟩

private structure Safe (allow : Bool → Nat → Nat → Bool) (s : State) (n : Nat) : Prop where
  dst : s.x0+n < limit
  src : s.x1+n ≤ limit
  sep : s.x1+n ≤ s.x0 ∨ s.x0+n ≤ s.x1
  wr : ∀ j k, j+k ≤ n → (k = 1 ∨ k = 8) → allow true (s.x0+j) k = true
  rd : ∀ j k, j+k ≤ n → (k = 1 ∨ k = 8) → allow false (s.x1+j) k = true

local macro "tailAt " h:ident i:num w:num : tactic => `(tactic|
  rw [tick _ _ _ _ $w (copyTailAt $h (i := $i) (by rfl)) (by decide) rfl,step,Option.bind_some])

private theorem bytes (h : Mapped m cache) (s : State) (i n x : Nat) (c z : Bool)
    (fuel : Nat) (safe : Safe allow s (i+n)) (budget : 4*n+1 ≤ fuel) :
    run allow (fetch m cache .copy) (stage s i n (loopPC n) x c z) fuel =
      some (done s (i+n)) := by
  induction n generalizing i x c z fuel with
  | zero =>
    obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+1 := ⟨fuel-1,by omega⟩
    rw [ret _ _ _ _ (copyTailAt h (i := 10) (by rfl))]
    rfl
  | succ n ih =>
    obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+4 := ⟨fuel-4,by omega⟩
    have live := Nat.mod_eq_of_lt (show s.x1+i < limit by have := safe.src; omega)
    have rd := safe.rd i 1 (by omega) (.inl rfl)
    rw [← live] at rd
    have wr := safe.wr i 1 (by omega) (.inl rfl)
    rw [tick _ _ _ _ 0x38401426 (copyTailAt h (i := 6) (by rfl)) (by decide) (by exact rd),step,Option.bind_some]
    rw [tick _ _ _ _ 0x38001466 (copyTailAt h (i := 7) (by rfl)) (by decide) (by exact wr),step,Option.bind_some]
    tailAt h 8 0xf1000442
    tailAt h 9 0x54ffffa1
    have di : (s.x0+(i+1))%limit = s.x0+(i+1) := by
      rw [PlatformCPU.inc (by have := safe.dst; omega)]
    have pc : (if !decide (n+1 = 1) then branch 0x1c8 0x54ffffa1 else 0x1c8+4)
        = loopPC n := by cases n <;> rfl
    have stores := copyChunk s.mem s.x0 s.x1 i 1 (by have := safe.sep; omega)
    simp only [stage,loopPC,Nat.succ_ne_zero,↓reduceIte,PlatformCPU.cond,sub,cmp,
      postLoad,postStore,Nat.reduceAdd,pc,di,live,stores,Nat.add_assoc]
    rw [show i+n.succ = i+1+n by omega] at safe ⊢
    exact ih (i+1) _ _ _ fuel safe (by omega)

private theorem remainder (h : Mapped m cache) (s : State) (i n x : Nat) (c z : Bool)
    (fuel : Nat) (safe : Safe allow s (i+n)) (small : n < 8) (budget : 33 ≤ fuel) :
    run allow (fetch m cache .copy) (stage s i n 0x1ac x c z) fuel =
      some (done s (i+n)) := by
  obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+4 := ⟨fuel-4,by omega⟩
  tailAt h 2 0xf1002042
  tailAt h 3 0x54ffffa2
  simp only [stage,PlatformCPU.cond,sub,cmp,Nat.reduceAdd,
    show ¬8 ≤ n by omega,decide_false,Bool.false_eq_true,↓reduceIte]
  tailAt h 4 0xb1002042
  tailAt h 5 0x540000a0
  have pc : (if decide (n = 0) then branch 0x1b8 0x540000a0 else 0x1b8+4)
      = loopPC n := by cases n <;> rfl
  simp only [PlatformCPU.cond,plus,PlatformCPU.restore small,Nat.reduceAdd,pc]
  exact bytes h s i n _ _ _ fuel safe (by omega)

private theorem words (h : Mapped m cache) (s : State) (i n x : Nat) (c z : Bool)
    (fuel : Nat) (safe : Safe allow s (i+n)) (budget : 4*(n/8)+33 ≤ fuel) :
    run allow (fetch m cache .copy) (stage s i n 0x1ac x c z) fuel =
      some (done s (i+n)) := by
  generalize eq : n/8 = k at budget
  induction k generalizing i n x c z fuel with
  | zero => exact remainder h s i n x c z fuel safe (by omega) (by omega)
  | succ k ih =>
    obtain ⟨fuel,rfl⟩ : ∃ j, fuel = j+4 := ⟨fuel-4,by omega⟩
    tailAt h 2 0xf1002042
    tailAt h 3 0x54ffffa2
    have dec : 8 ≤ n := by omega
    simp only [stage,PlatformCPU.cond,sub,cmp,Nat.reduceAdd,dec,decide_true,↓reduceIte]
    have live := Nat.mod_eq_of_lt (show s.x1+i < limit by have := safe.src; omega)
    have rd := safe.rd i 8 (by omega) (.inr rfl)
    rw [← live] at rd
    have wr := safe.wr i 8 (by omega) (.inr rfl)
    rw [tick _ _ _ _ 0xf8408426 (copyTailAt h (i := 0) (by rfl)) (by decide) (by exact rd),step,Option.bind_some]
    rw [tick _ _ _ _ 0xf8008466 (copyTailAt h (i := 1) (by rfl)) (by decide) (by exact wr),step,Option.bind_some]
    have di : (s.x0+(i+8))%limit = s.x0+(i+8) := by
      rw [PlatformCPU.inc (by have := safe.dst; omega)]
    have stores := copyChunk s.mem s.x0 s.x1 i 8 (by have := safe.sep; omega)
    simp only [postLoad,postStore,di,live,stores,Nat.add_assoc,minus,dec,↓reduceIte]
    rw [show i+n = i+8+(n-8) by omega] at safe ⊢
    exact ih (i+8) (n-8) _ _ _ fuel safe (by omega) (by omega)

/-- Every dynamic read and write lies in a permitted subrange. -/
theorem checked (allow : Bool → Nat → Nat → Bool) (h : Mapped m cache) (s : State) (start : s.pc = 0)
    (len : s.x2 < 64) (ptr : s.x1 < limit) (src : s.x1+s.x2 ≤ limit) (dst : s.x0+s.x2 < limit)
    (sep : s.x1+s.x2 ≤ s.x0 ∨ s.x0+s.x2 ≤ s.x1) {fuel : Nat} (enough : 67 ≤ fuel)
    (wr : ∀ i n, i+n ≤ s.x2 → (n = 1 ∨ n = 8) → allow true (s.x0+i) n = true)
    (rd : ∀ i n, i+n ≤ s.x2 → (n = 1 ∨ n = 8) → allow false (s.x1+i) n = true) :
    run allow (fetch m cache .copy) s fuel =
      some ⟨s.lr,s.sp,s.x0,copy s.mem s.x0 s.x1 s.x2⟩ := by
  obtain ⟨fuel,rfl⟩ : ∃ k, fuel = k+6 := ⟨fuel-6,by omega⟩
  have init : {s with pc := 0} = s := by rw [← start]
  have head := headRun (allow := allow) h s len src sep fuel
  rw [init] at head
  rw [head]
  have go := words (allow := allow) h s 0 s.x2 s.x6 false false fuel
    (by rw [Nat.zero_add]; exact ⟨dst,src,sep,wr,rd⟩) (by omega)
  rw [Nat.zero_add] at go
  simp only [stage,Nat.add_zero,Nat.mod_eq_of_lt ptr] at go
  exact go

theorem copied (h : Mapped m cache) (s : State) (start : s.pc = 0)
    (len : s.x2 < 64) (ptr : s.x1 < limit) (src : s.x1+s.x2 ≤ limit) (dst : s.x0+s.x2 < limit)
    (sep : s.x1+s.x2 ≤ s.x0 ∨ s.x0+s.x2 ≤ s.x1) {fuel : Nat} (enough : 67 ≤ fuel) :
    PlatformCPU.run (fetch m cache .copy) s fuel =
      some ⟨s.lr,s.sp,s.x0,copy s.mem s.x0 s.x1 s.x2⟩ := by
  exact PlatformBus.erase _ _ _ _ (checked (fun _ _ _ => true) h s start len ptr src dst sep enough
    (fun _ _ _ _ => rfl) (fun _ _ _ _ => rfl))

end
end Fastpq.Security.PlatformCopy
