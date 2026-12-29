import FastpqInvCone
import FastpqInvSplit

/-! Termination of Graviola's ten blocks of 59 half-delta divsteps.
The bound uses integer arithmetic throughout. With n steps remaining
the allowed maximum of the 32 forms is 1200000·(625/463)^n. The forms
on the vertical axis have coefficient 1350074, so at n = 0 they force
the integral second coordinate to vanish. -/
namespace Fastpq.Security.InvTermination
open InvSteps (State run initial Odd)
open InvCone (Hull dot rows)
open SignatureInput (prime)
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

def Safe (s : State) (n : Nat) :=
  Hull (463^n*s.f) (463^n*s.g) (1200000*625^n)

/-- Both endpoints of the input segment (p,0)..(p,p) lie in the
initial polygon. All intermediate residues use the same inequalities. -/
theorem enter (z : Nat) : Safe (initial z) 590 := by
  have vertex : rows.all (fun w => decide (w.1 ≤ 1460000 ∧ w.1+w.2 ≤ 1460000)) =
      true := by decide +kernel
  have start : (463:Int)^590 * (1460000 * prime) ≤ 1200000*625^590 := by decide +kernel
  let a : Int := z%prime
  have la : 0 ≤ a := Int.natCast_nonneg _
  have ha : a < (prime:Int) := Int.ofNat_lt.mpr (Nat.mod_lt _ (by decide))
  intro w hw
  obtain ⟨l,r⟩ := of_decide_eq_true (List.all_eq_true.mp vertex w hw)
  have bound : w.1*prime + w.2*a ≤ 1460000*prime := by
    have sum := Int.add_le_add
      (Int.mul_le_mul_of_nonneg_right l (show 0 ≤ (prime:Int)-a by omega))
      (Int.mul_le_mul_of_nonneg_right r la)
    rw [Int.mul_sub,Int.mul_sub,Int.add_mul] at sum
    omega
  have eq : dot w (463^590*prime) (463^590*a) = 463^590*(w.1*prime+w.2*a) := by
    unfold dot
    rw [Int.mul_add,Int.mul_left_comm w.1,Int.mul_left_comm w.2]
  change dot w (463^590*prime) (463^590*a) ≤ _
  rw [eq]
  exact Int.le_trans (Int.mul_le_mul_of_nonneg_left bound (Int.pow_nonneg (by decide))) start

private theorem weighted (v : InvCone.V) (m x y : Int) :
    dot v (m*x) (m*y) = m * dot v x y := by
  unfold dot
  grind

/-- Apply the excursion certificate to the two coordinates multiplied
by the common denominator. The excursion consumes 2r+1 steps. -/
theorem advance (s t : State) (r n : Nat) (k : Int)
    (safe : Safe s (2*r+1+n)) (first : s.g = 2^r*t.f)
    (lo : 1 ≤ k) (hi : k ≤ 2*2^r-1) (second : 2*2^r*t.g = k*t.f-s.f) :
    Safe t n := by
  let m : Int := 463^(2*r+1+n)
  let b : Int := 1200000*625^(2*r+1+n)
  have h : Hull (m*s.f) (2^r*(m*t.f)) b := by
    rw [Int.mul_left_comm,← first]
    exact safe
  have eq : 2*2^r*(m*t.g) = k*(m*t.f)-m*s.f := by
    rw [Int.mul_left_comm,second,Int.mul_sub,Int.mul_left_comm m k]
  have pos : 0 ≤ b := Int.mul_nonneg (by decide) (Int.pow_nonneg (by decide))
  intro v hv
  have shrink := InvCone.contract pos r k (m*t.f) (m*t.g) h lo hi eq v hv
  have pos' : 0 < (625:Int)^(2*r+1)*463^(2*r+1) :=
    Int.mul_pos (Int.pow_pos (by decide)) (Int.pow_pos (by decide))
  have e1 : InvCone.q r * dot v (m*t.f) (m*t.g) =
      625^(2*r+1)*463^(2*r+1) * dot v (463^n*t.f) (463^n*t.g) := by
    rw [weighted,weighted,InvCone.q]
    unfold m
    rw [Int.pow_add]
    grind
  have e2 : 463^(2*r+1)*b = 625^(2*r+1)*463^(2*r+1)*(1200000*625^n) := by
    unfold b
    rw [Int.pow_add 625]
    grind
  rw [e1,e2] at shrink
  exact Int.le_of_mul_le_mul_left shrink pos'

private theorem ratio (r n : Nat) (h : n ≤ 2*r) : (625:Int)^n ≤ 463^n * 2^r := by
  induction r generalizing n with
  | zero =>
    obtain rfl : n = 0 := by omega
    decide
  | succ r ih =>
    have pos : 0 < (2:Int)^r := Int.pow_pos (by decide)
    rw [Int.pow_succ 2]
    match n with
    | 0 => simp only [Int.pow_zero]; omega
    | 1 => simp only [Int.pow_one]; omega
    | m+2 =>
      have recBound := ih m (by omega)
      have nonneg : 0 ≤ (463:Int)^m * 2^r :=
        Int.mul_nonneg (Int.pow_nonneg (by decide)) (Int.pow_nonneg (by decide))
      rw [Int.pow_add 625,Int.pow_add 463]
      have eq : (463:Int)^m * 463^2 * (2^r*2) = 463^m * 2^r * (2*463^2) := by grind
      rw [eq]
      exact Int.le_trans (Int.mul_le_mul_of_nonneg_right recBound (by decide))
        (Int.mul_le_mul_of_nonneg_left (by decide) nonneg)

/-- A nonzero second coordinate surviving r initial halvings is at
least 2^r in absolute value. Even when the budget ends before the
counter returns to one, that contradicts the vertical bounds. -/
theorem room (s : State) (n r : Nat) (a : Int) (safe : Safe s n)
    (eq : s.g = 2^r*a) (nz : a ≠ 0) : 2*r+1 ≤ n := by
  by_cases h : n ≤ 2*r
  · have pos : 0 < (463:Int)^n * 2^r :=
      Int.mul_pos (Int.pow_pos (by decide)) (Int.pow_pos (by decide))
    have right := safe (0,1350074) (by decide +kernel)
    have left := safe (0,-1350074) (by decide +kernel)
    simp only [dot,Int.zero_mul,Int.zero_add,eq,← Int.mul_assoc] at right left
    have high := ratio _ _ h
    by_cases ha : 1 ≤ a
    · have product := Int.mul_le_mul_of_nonneg_left ha (Int.le_of_lt pos)
      rw [Int.mul_assoc,Int.mul_assoc,← Int.mul_assoc ((463:Int)^n)] at right
      omega
    · have product := Int.mul_le_mul_of_nonneg_left (show a ≤ -1 by omega) (Int.le_of_lt pos)
      rw [Int.mul_assoc,Int.mul_assoc,← Int.mul_assoc ((463:Int)^n)] at left
      omega
  · omega

theorem finish (s : State) (n : Nat) (hd : s.d = 1) (ho : Odd s)
    (safe : Safe s n) : (run s n).g = 0 := by
  induction n using Nat.strongRecOn generalizing s with
  | ind n ih =>
    by_cases zero : (run s n).g = 0
    · exact zero
    obtain ⟨r,a,eq,nz,possibility⟩ := InvSplit.split s n hd ho zero
    have full := room s n r a safe eq nz
    rcases possibility with short|⟨_,rest⟩
    · omega
    obtain ⟨delta,first,k,lo,hi,second⟩ := rest
    rw [← first] at eq second
    let m := n-(2*r+1)
    have cut : 2*r+1+m = n := Nat.add_sub_of_le full
    have ready := advance s (run s (2*r+1)) r m k (by rw [cut]; exact safe) eq lo hi second
    rw [← cut,InvSteps.append]
    exact ih m (by omega) _ delta (InvSteps.odd s ho _) ready

/-- Every residue, including zero, reaches g = 0 before inversion exits. -/
theorem terminal (z : Nat) : (run (initial z) 590).g = 0 :=
  finish _ _ rfl (InvSteps.started z).1 (enter z)

theorem signed (z : Nat) (nz : z % prime ≠ 0) :
    (run (initial z) 590).f = 1 ∨ (run (initial z) 590).f = -1 :=
  InvSteps.terminal nz 590 (terminal z)

end Fastpq.Security.InvTermination
