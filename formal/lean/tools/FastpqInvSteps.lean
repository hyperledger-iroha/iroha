import FastpqGroupInverse

/-! One divstep of the Graviola arm64 verifier. The delta register holds
twice the half-integer delta. The conditional compare selects the swap
on an odd second argument and a nonnegative delta. -/
namespace Fastpq.Security.InvSteps
open SignatureInput (prime)
set_option maxHeartbeats 1600000

structure State where
  d : Int
  f : Int
  g : Int
  deriving Repr, DecidableEq

inductive Dir where
  | even
  | plus
  | swap
  deriving Repr, DecidableEq

def pick (s : State) : Dir :=
  if s.g % 2 = 0 then .even else if 0 ≤ s.d then .swap else .plus

def move (s : State) : Dir → State
  | .even => ⟨s.d+2, s.f, s.g/2⟩
  | .plus => ⟨s.d+2, s.f, (s.g+s.f)/2⟩
  | .swap => ⟨2-s.d, s.g, (s.g-s.f)/2⟩

def step (s : State) := move s (pick s)

def run (s : State) : Nat → State
  | 0 => s
  | n+1 => step (run s n)

def initial (z : Nat) : State := ⟨1,prime,z%prime⟩

def Odd (s : State) : Prop := s.f % 2 = 1

def UnitGcd (s : State) : Prop := ∀ r : Int, r ∣ s.f → r ∣ s.g → r.natAbs ∣ 1

def Small (s : State) (b : Int) : Prop := -b < s.f ∧ s.f < b ∧ -b < s.g ∧ s.g < b

theorem append (s : State) (n k : Nat) : run s (n+k) = run (run s n) k := by
  induction k with
  | zero => rfl
  | succ k ih => rw [← Nat.add_assoc,run,ih]; rfl

theorem started (z : Nat) : Odd (initial z) ∧ Small (initial z) (2^255) := by
  have := Nat.mod_lt z (show 0 < prime by decide)
  unfold Odd Small initial
  simp only
  unfold prime at *
  omega

theorem coprime (z : Nat) (h : z % prime ≠ 0) : UnitGcd (initial z) := by
  have e := GroupFermat.coprime (x := z%prime) GroupCertificate.modulus (by rwa [Nat.mod_mod])
  intro r hf hg
  have a := Int.natAbs_dvd_natAbs.mpr hf
  have b := Int.natAbs_dvd_natAbs.mpr hg
  rw [← e.gcd_eq_one]
  exact Nat.dvd_gcd a b

theorem odd_step (s : State) (o : Odd s) : Odd (step s) := by
  unfold step pick Odd at *
  split
  · exact o
  · split <;> simp only [move] <;> omega

theorem odd (s : State) (o : Odd s) (n : Nat) : Odd (run s n) := by
  induction n with
  | zero => exact o
  | succ n ih => exact odd_step _ ih

theorem small (s : State) (b : Int) (h : Small s b) (n : Nat) : Small (run s n) b := by
  induction n with
  | zero => exact h
  | succ n ih =>
    rw [run,step]
    unfold Small at ih ⊢
    cases pick (run s n) <;> simp only [move] <;> omega

theorem delta (s : State) (n : Nat) :
    (run s n).d.natAbs ≤ s.d.natAbs + 2*n ∧ (run s n).d % 2 = s.d % 2 := by
  induction n with
  | zero => simp [run]
  | succ n ih =>
    rw [run,step]
    cases pick (run s n) <;> simp only [move] <;> omega

theorem unit_step (s : State) (o : Odd s) (u : UnitGcd s) : UnitGcd (step s) := by
  unfold Odd at o
  unfold step pick
  split
  · intro r ⟨a,ha⟩ ⟨b,hb⟩
    simp only [move] at ha hb
    exact u r ⟨a,ha⟩ ⟨b*2, by rw [← Int.mul_assoc,← hb]; omega⟩
  · split
    · intro r ⟨a,ha⟩ ⟨b,hb⟩
      simp only [move] at ha hb
      exact u r ⟨a-b*2,by rw [Int.mul_sub,← Int.mul_assoc,← hb,← ha]; omega⟩ ⟨a,ha⟩
    · intro r ⟨a,ha⟩ ⟨b,hb⟩
      simp only [move] at ha hb
      exact u r ⟨a,ha⟩ ⟨b*2-a,by rw [Int.mul_sub,← Int.mul_assoc,← hb,← ha]; omega⟩

theorem unit (s : State) (o : Odd s) (u : UnitGcd s) (n : Nat) : UnitGcd (run s n) := by
  induction n with
  | zero => exact u
  | succ n ih => exact unit_step _ (odd s o n) ih

theorem terminal {z : Nat} (h : z % prime ≠ 0) (n : Nat) (done : (run (initial z) n).g = 0) :
    (run (initial z) n).f = 1 ∨ (run (initial z) n).f = -1 := by
  have u := unit _ (started z).1 (coprime z h) n
  have e := u _ (Int.dvd_refl _) (by rw [done]; exact Int.dvd_zero _)
  have e' := Nat.eq_one_of_dvd_one e
  omega

end Fastpq.Security.InvSteps
