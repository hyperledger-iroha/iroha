import FastpqInvMatrix

/-! The branch sequence of n divsteps depends only on the low n bits.
A perturbation divisible by 2^n survives the n halvings as the same
matrix applied to its quotient. This also explains how Graviola packs
two transition coefficients above the low bits of a register. -/
namespace Fastpq.Security.InvPrecision
open InvSteps InvMatrix
set_option maxHeartbeats 1600000

def shift (s : State) (c x y : Int) : State := ⟨s.d,s.f+c*x,s.g+c*y⟩

theorem branch (s : State) (c x y : Int) : pick (shift s (2*c) x y) = pick s := by
  unfold pick shift
  simp only [Int.mul_assoc,Int.add_mul_emod_self_left]

theorem advance (s : State) (c x y : Int) (m : Mat) :
    step (shift s (2*c) (dot m.x x y) (dot m.y x y)) =
      shift (step s) c (dot (update m (pick s)).x x y) (dot (update m (pick s)).y x y) := by
  rw [step,branch,step]
  cases pick s <;> simp only [move,shift,update,dot,twice,State.mk.injEq,Int.mul_assoc]
  · rw [Int.add_mul_ediv_left _ _ (by decide : (2:Int) ≠ 0)]
    grind
  · rw [show s.g + 2*(c*(m.y.a*x+m.y.b*y)) + (s.f + 2*(c*(m.x.a*x+m.x.b*y))) =
      s.g + s.f + 2*(c*((m.y.a+m.x.a)*x+(m.y.b+m.x.b)*y)) by grind,
      Int.add_mul_ediv_left _ _ (by decide : (2:Int) ≠ 0)]
    grind
  · rw [show s.g + 2*(c*(m.y.a*x+m.y.b*y)) - (s.f + 2*(c*(m.x.a*x+m.x.b*y))) =
      s.g - s.f + 2*(c*((m.y.a-m.x.a)*x+(m.y.b-m.x.b)*y)) by grind,
      Int.add_mul_ediv_left _ _ (by decide : (2:Int) ≠ 0)]
    grind

theorem trajectory (s : State) (n : Nat) (c x y : Int) :
    matrix (shift s (2^n*c) x y) n = matrix s n ∧
    run (shift s (2^n*c) x y) n = shift (run s n) c
      (dot (matrix s n).x x y) (dot (matrix s n).y x y) := by
  induction n generalizing c with
  | zero => simp [run,matrix,one,dot]
  | succ n ih =>
    obtain ⟨a,b⟩ := ih (2*c)
    rw [Int.pow_succ,Int.mul_assoc,matrix,matrix,a,b,branch,run,b,advance,run]
    exact ⟨rfl,rfl⟩

def Close (s t : State) (n : Nat) : Prop :=
  s.d = t.d ∧ s.f%2^n = t.f%2^n ∧ s.g%2^n = t.g%2^n

private theorem offset (x y : Int) (n : Nat) (h : x%2^n = y%2^n) :
    x + 2^n*(y/2^n-x/2^n) = y := by
  have a := Int.emod_add_mul_ediv x (2^n)
  have b := Int.emod_add_mul_ediv y (2^n)
  rw [Int.mul_sub]
  omega

theorem agree {s t : State} {n : Nat} (h : Close s t n) :
    matrix s n = matrix t n ∧ (run s n).d = (run t n).d := by
  obtain ⟨d,f,g⟩ := h
  have eq : shift s (2^n*1) (t.f/2^n-s.f/2^n) (t.g/2^n-s.g/2^n) = t := by
    rw [Int.mul_one,shift,offset _ _ _ f,offset _ _ _ g,d]
  have p := trajectory s n 1 (t.f/2^n-s.f/2^n) (t.g/2^n-s.g/2^n)
  rw [eq] at p
  exact ⟨p.1.symm,(congrArg State.d p.2).symm⟩

def flip (s : State) : State := ⟨s.d,-s.f,-s.g⟩

theorem direction (s : State) : pick (flip s) = pick s := by
  have e : (-s.g)%2 = s.g%2 := by omega
  by_cases h : s.g%2 = 0
  · simp [pick,flip,e,h]
  · by_cases d : 0 ≤ s.d <;> simp [pick,flip,e,h,d]

theorem opposite (s : State) (o : Odd s) :
    step (flip s) = flip (step s) := by
  unfold Odd at o
  rw [step,direction,step]
  unfold pick
  split
  · simp [move,flip]
    omega
  · split <;> simp [move,flip] <;> omega

theorem signs (s : State) (o : Odd s) (n : Nat) :
    matrix (flip s) n = matrix s n ∧ run (flip s) n = flip (run s n) := by
  induction n with
  | zero => exact ⟨rfl,rfl⟩
  | succ n ih =>
    rw [matrix,matrix,ih.1,ih.2,direction,run,ih.2,opposite _ (odd s o n),run]
    exact ⟨rfl,rfl⟩

end Fastpq.Security.InvPrecision
