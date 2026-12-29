import FastpqInvSteps

/-! A block of divsteps starting with twice-delta one. An initial string
of even halvings ends at the first odd second argument or the step limit.
After the swap the next r steps keep the first argument fixed. Their
parities determine the coefficient in the resulting linear relation. -/
namespace Fastpq.Security.InvSplit
open InvSteps
set_option maxHeartbeats 1200000

theorem stay_zero (s : State) (hz : s.g = 0) (n : Nat) : (run s n).g = 0 := by
  induction n with
  | zero => exact hz
  | succ n ih => simp [run,step,pick,ih,move]

/-- Stop at the first odd g or after exactly n halvings. This form also
covers negative inputs because every division in the prefix is exact. -/
theorem halvings (s : State) (n : Nat) (hd : s.d = 1) :
    ∃ r : Nat, ∃ a : Int, r ≤ n ∧ s.g = (2:Int)^r*a ∧
      (run s r).d = 1+2*(r : Int) ∧ (run s r).f = s.f ∧ (run s r).g = a ∧
      (r = n ∨ a%2 = 1) := by
  induction n with
  | zero => exact ⟨0,s.g,by decide,by simp,by simpa [run] using hd,rfl,rfl,.inl rfl⟩
  | succ n ih =>
    obtain ⟨r,a,hr,e,d,f,g,stop⟩ := ih
    by_cases odd : a%2 = 1
    · exact ⟨r,a,by omega,e,d,f,g,.inr odd⟩
    obtain rfl : r = n := by omega
    have even : a%2 = 0 := by omega
    have eq : s.g = (2:Int)^(r+1)*(a/2) := by
      rw [Int.pow_succ,Int.mul_assoc,show 2*(a/2) = a by omega,e]
    refine ⟨r+1,a/2,Nat.le_refl _,eq,?_,?_,?_,.inl rfl⟩
    all_goals simp only [run,step,pick,g,even,↓reduceIte,move,d,f] <;> omega

/-- Following the swap, an even step keeps k while an odd step adds
the current denominator to k. The denominator doubles in either case. -/
theorem afterSwap (t : State) (r : Nat) (a f : Int)
    (td : t.d = 1-2*(r : Int)) (tf : t.f = a) (tg : 2*t.g = a-f)
    (odd : a%2 = 1) (j : Nat) (hj : j ≤ r) :
    (run t j).d = 1-2*(r : Int)+2*(j : Int) ∧ (run t j).f = a ∧
      ∃ k : Int, 1 ≤ k ∧ k ≤ 2*(2:Int)^j-1 ∧
        2*(2:Int)^j*(run t j).g = k*a-f := by
  induction j with
  | zero =>
    simp only [run,td,tf,Int.natCast_zero,Int.mul_zero,Int.add_zero,Int.pow_zero,Int.mul_one]
    exact ⟨trivial,trivial,1,by decide,by decide,by rw [Int.one_mul,tg]⟩
  | succ j ih =>
    obtain ⟨d,e,k,lo,hi,value⟩ := ih (by omega)
    have negative : ¬ 0 ≤ (run t j).d := by omega
    have denom : 2*(2:Int)^(j+1) = (2*(2:Int)^j)*2 := by
      rw [Int.pow_succ,Int.mul_assoc]
    by_cases even : (run t j).g%2 = 0
    · have exactHalf : 2*((run t j).g/2) = (run t j).g := by omega
      simp only [run,step,pick,even,↓reduceIte,move,e]
      refine ⟨by omega,trivial,k,lo,?_,?_⟩
      · rw [denom]; omega
      · rw [denom,Int.mul_assoc,exactHalf,value]
    · have exactHalf : 2*(((run t j).g+a)/2) = (run t j).g+a := by omega
      simp only [run,step,pick,even,negative,↓reduceIte,move,e]
      refine ⟨by omega,trivial,k+2*(2:Int)^j,by omega,?_,?_⟩
      · rw [denom]; omega
      · rw [denom,Int.mul_assoc,exactHalf,Int.mul_add,value,Int.add_mul]
        omega

/-- A complete block returns to twice-delta one in 2r+1 steps.
If the remaining budget is shorter, the initial power of two is still
available for the size estimate. -/
theorem split (s : State) (n : Nat) (hd : s.d = 1) (ho : Odd s) (hn : (run s n).g ≠ 0) :
    ∃ r : Nat, ∃ a : Int, s.g = (2:Int)^r * a ∧ a ≠ 0 ∧
      (n ≤ 2*r ∨ (2*r+1 ≤ n ∧
        (let t := run s (2*r+1)
         t.d = 1 ∧ t.f = a ∧ ∃ k : Int, 1 ≤ k ∧ k ≤ 2*(2:Int)^r - 1 ∧
           2*(2:Int)^r*t.g = k*a - s.f))) := by
  obtain ⟨r,a,hr,e,d,f,g,stop⟩ := halvings s n hd
  have nz : a ≠ 0 := by
    intro z
    apply hn
    rw [← Nat.add_sub_of_le hr,InvSteps.append]
    exact stay_zero _ (g.trans z) _
  refine ⟨r,a,e,nz,?_⟩
  by_cases short : n ≤ 2*r
  · exact .inl short
  have odd : a%2 = 1 := by omega
  have swap : pick (run s r) = .swap := by
    simp only [pick,g,odd,show 0 ≤ (run s r).d by omega,↓reduceIte]
    decide
  let t := run s (r+1)
  have td : t.d = 1-2*(r : Int) := by
    simp only [t,run,step,swap,move,d]
    omega
  have tf : t.f = a := by simp only [t,run,step,swap,move,g]
  have tg : 2*t.g = a-s.f := by
    simp only [t,run,step,swap,move,g,f]
    unfold Odd at ho
    omega
  obtain ⟨delta,first,coeff⟩ := afterSwap t r a s.f td tf tg odd r (Nat.le_refl _)
  refine .inr ⟨by omega,?_⟩
  rw [show 2*r+1 = r+1+r by omega,InvSteps.append]
  exact ⟨show (run t r).d = 1 by omega,first,coeff⟩

end Fastpq.Security.InvSplit
