import RankFold
import RoundCount

/-!
Interactive bound for the rank reduction using the same adaptive plan
and finite alphabet as the projection count. Challenges are independent
and uniform before any guard check. An abort cannot cause acceptance.
-/
namespace RankCount
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount RankFold
open RoundCount (Plan over)
open scoped Classical
variable {K : Type} [Field K]

theorem difference (s t : K) (a b : K × K) (x : K) :
    updateY s a x - updateY t b x =
    updateY (s-t) (a.1-b.1,a.2-b.2) x := by
  unfold updateY
  dsimp
  grind

private theorem not_three (z : K) (p : K × K) (nz : z ≠ 0)
    (x y t : K) (nd : [x,y,t].Nodup)
    (hx : updateY z p x = 0) (hy : updateY z p y = 0) (ht : updateY z p t = 0) :
    False := by
  have e : [p.1,z,p.2] = [0,0,0] := by
    apply fixed_points [x,y,t] [p.1,z,p.2] [0,0,0] rfl rfl nd
    intro r hr
    have root : updateY z p r = 0 := by simp at hr; grind
    simp only [horner]
    unfold updateY at root
    grind
  simp only [List.cons.injEq] at e
  grind

theorem two (s : List K) (nd : s.Nodup) (z : K) (p : K × K) (nz : z ≠ 0) :
    s.countP (fun r => decide (updateY z p r = 0)) ≤ 2 := by
  let f := fun r => decide (updateY z p r = 0)
  rw [List.countP_eq_length_filter]
  have all (r) (hr : r ∈ s.filter f) : updateY z p r = 0 :=
    of_decide_eq_true (List.mem_filter.mp hr).2
  have uniq := nd.filter f
  change (s.filter f).length ≤ 2
  generalize s.filter f = xs at *
  match xs with
  | [] | [_] | [_,_] => simp
  | x::y::t::xs =>
    have clean : [x,y,t].Nodup := by simp at uniq ⊢; grind
    exact False.elim (not_three z p nz x y t clean (all x (by simp))
      (all y (by simp)) (all t (by simp)))

variable (d : Alphabet K)

noncomputable def matchesAt : (n : Nat) → Plan K n → K → Nat
  | 0, .done, z => if z = 0 then 1 else 0
  | n+1, .ask p rest, z =>
    over (fun x => matchesAt n (rest x) (updateY z p x)) d.elems

omit [Field K] in
private theorem bound (s : List K) (f : K → Nat) (m : Nat) (h : ∀ x, f x ≤ m) :
    over f s ≤ s.length * m := by
  induction s with
  | nil => simp [over]
  | cons x s ih =>
    rw [over,List.length_cons,Nat.succ_mul,Nat.add_comm (s.length*m)]
    exact Nat.add_le_add (h x) ih

theorem all (n : Nat) (t : Plan K n) (z : K) : matchesAt d n t z ≤ q d ^ n := by
  induction n generalizing z with
  | zero => cases t; simp [matchesAt]; split <;> decide
  | succ n ih =>
    cases t with
    | ask p rest =>
      rw [matchesAt,Nat.pow_succ,Nat.mul_comm]
      exact bound _ _ _ (fun x => ih (rest x) _)

omit [Field K] in
private theorem branch (s : List K) (f : K → Nat) (p : K → Bool) (m b c : Nat)
    (h : ∀ x, f x * c ≤ m + (if p x then 1 else 0)*b) :
    over f s * c ≤ s.length*m + s.countP p*b := by
  induction s with
  | nil => simp [over]
  | cons x s ih =>
    rw [over,List.length_cons,List.countP_cons,Nat.add_mul,Nat.succ_mul,Nat.add_mul]
    have := h x
    omega

theorem rounds (n : Nat) (t : Plan K n) (z : K) (nz : z ≠ 0) :
    matchesAt d n t z * q d ≤ (2*n) * q d ^ n := by
  induction n generalizing z with
  | zero => cases t; simp [matchesAt,nz]
  | succ n ih =>
    cases t with
    | ask p rest =>
      let f := fun x => matchesAt d n (rest x) (updateY z p x)
      let fail := fun x => decide (updateY z p x = 0)
      have col (x : K) : f x * q d ≤ (2*n)*q d^n +
          (if fail x then 1 else 0)*q d^(n+1) := by
        by_cases a : updateY z p x = 0
        · simp only [fail,a,decide_true,if_true,Nat.one_mul]
          have hh : f x ≤ q d ^ n := all d n (rest x) _
          rw [Nat.pow_succ]
          exact Nat.le_trans (Nat.mul_le_mul_right _ hh) (Nat.le_add_left _ _)
        · simp only [fail,decide_eq_true_eq,a,if_false,Nat.zero_mul,Nat.add_zero]
          exact ih (rest x) _ a
      have h := branch d.elems f fail _ _ _ col
      have small : d.elems.countP fail ≤ 2 := two _ d.once z p nz
      have hh := Nat.add_le_add_left (Nat.mul_le_mul_right (q d^(n+1)) small)
        (d.elems.length * (2*n*q d^n))
      rw [matchesAt]
      apply Nat.le_trans h
      apply Nat.le_trans hh
      change q d * (2*n*q d^n) + _ ≤ _
      rw [Nat.mul_succ,Nat.add_mul,Nat.pow_succ]
      rw [Nat.mul_comm (q d) _, Nat.mul_assoc (2*n)]
      exact Nat.le_refl _

/-- Rank 16 reduces to one bilinear term in four adaptive rounds. -/
theorem rank16_bound (t : Plan K 4) (z : K) (nz : z ≠ 0) :
    matchesAt d 4 t z * q d ≤ 8 * q d ^ 4 := rounds d 4 t z nz

#print axioms difference
#print axioms two
#print axioms all
#print axioms rounds
#print axioms rank16_bound
end RankCount
