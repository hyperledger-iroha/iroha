import FastpqInvPacked
import FastpqInvPrecision

/-! Tracking both signed coefficients through one packed group of 19 or
20 divsteps. Exact arithmetic bounds justify the signed shifts, including
the doubled numerator held in X5 before the next test. -/
namespace Fastpq.Security.InvBlock
open InvSteps InvMatrix InvPrecision InvPacked
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def low (s : State) : State := ⟨s.d,s.f%2^20,s.g%2^20⟩
def init (s : State) : State := ⟨s.d,initF s.f,initG s.g⟩
def stride (n : Nat) : Int := 2^(41-n)
def packed (c w : Int) (r : InvMatrix.Row) := pack c w r.a r.b

theorem nearby (s : State) (n : Nat) (h : n ≤ 20) : Close (low s) s n := by
  have dv : (2:Int)^n ∣ 2^20 :=
    ⟨2^(20-n),by rw [← Int.pow_add,Nat.add_sub_of_le h]⟩
  exact ⟨rfl, Int.emod_emod_of_dvd _ dv, Int.emod_emod_of_dvd _ dv⟩

theorem size (s : State) (n : Nat) : Small (run (low s) n) (2^20) := by
  apply small
  unfold Small low
  simp only
  omega

theorem power (n : Nat) (hn : n ≤ 20) :
    2^21 ≤ stride n ∧ stride n*(2:Int)^n = 2^41 := by
  unfold stride
  have h : (2:Nat)^21 ≤ 2^(41-n) := Nat.pow_le_pow_right (by decide) (by omega)
  exact ⟨by simpa only [Int.natCast_pow,Int.cast_ofNat_Int] using Int.ofNat_le.mpr h,
    by rw [← Int.pow_add,Nat.sub_add_cancel (by omega : n ≤ 41)]⟩

private theorem convert (c w : Int) (r : InvMatrix.Row) :
    w + c * dot r (-1) (-(2^21)) = packed c w r := by
  unfold packed pack dot
  grind

theorem encoded (s : State) (n : Nat) (hn : n ≤ 20) :
    run (init s) n =
      ⟨(run s n).d,packed (stride n) (run (low s) n).f (matrix s n).x,
        packed (stride n) (run (low s) n).g (matrix s n).y⟩ := by
  obtain ⟨mat,delta⟩ := agree (nearby s n hn)
  have e : shift (low s) (2^n * stride n) (-1) (-(2^21)) = init s := by
    rw [Int.mul_comm,(power n hn).2]
    simp only [low,shift,init,initF_eq,initG_eq,pack,State.mk.injEq]
    grind
  have h := (trajectory (low s) n (stride n) (-1) (-(2^21))).2
  rw [e,mat,shift,convert,convert,delta] at h
  exact h

theorem bounded (s : State) (n : Nat) (hn : n ≤ 20) :
    let z := run (init s) n
    (-2^63 ≤ z.f ∧ z.f < 2^63) ∧ (-2^63 ≤ z.g ∧ z.g < 2^63) ∧
      (0 < n → -2^63 ≤ 2*z.g ∧ 2*z.g < 2^63) := by
  rw [encoded s n hn]
  have ⟨h,eq⟩ := power n hn
  have p : (0:Int) < 2^n := Int.pow_pos (by decide)
  have ⟨a,b,_,strict⟩ := fit s n
  have ⟨f,g,r,t⟩ := size s n
  refine ⟨InvPacked.range _ _ _ _ _ h p eq ⟨Int.le_of_lt f,g⟩ a.1,
    InvPacked.range _ _ _ _ _ h p eq ⟨Int.le_of_lt r,t⟩ b.1,fun hn' =>
      doubled _ _ _ _ _ h p eq ⟨Int.le_of_lt r,t⟩ b.1 ⟨b.2.2.1,strict ?_⟩⟩
  cases n with
  | zero => omega
  | succ n => rw [Int.pow_succ]; omega

theorem odd_init (s : State) (o : Odd s) : Odd (init s) := by
  unfold Odd at *
  simp only [init,initF_eq,pack]
  omega

def negative (r : InvMatrix.Row) : InvMatrix.Row := ⟨-r.a,-r.b⟩
def negate (m : Mat) : Mat := ⟨negative m.x,negative m.y⟩
def takeRow (x : BitVec 64) (n : Nat) : InvMatrix.Row :=
  let r := words x (41-n)
  ⟨r.1,r.2⟩

theorem extract (n : Nat) (hn : n = 20 ∨ n = 19) (w : Int) (r : InvMatrix.Row)
    (hw : -(2^20) < w ∧ w < 2^20) (h : Size r (2^n)) :
    takeRow (BitVec.ofInt 64 (packed (stride n) w r)) n = negative r := by
  have L := InvPacked.checked.2 w r.a r.b ⟨Int.le_of_lt hw.1,hw.2⟩
  rcases hn with rfl | rfl
  · have e := L.1 ⟨h.2.1,h.2.2.2.1⟩ ⟨h.2.2.1,h.2.2.2.2⟩
    unfold takeRow packed stride
    rw [show 41-20=21 by decide,e]; rfl
  · have e := L.2 ⟨Int.le_of_lt h.2.1,h.2.2.2.1⟩ ⟨Int.le_of_lt h.2.2.1,h.2.2.2.2⟩
    unfold takeRow packed stride
    rw [show 41-19=22 by decide,e]; rfl

end Fastpq.Security.InvBlock
