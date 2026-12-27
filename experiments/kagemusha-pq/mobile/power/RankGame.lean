import PowerGame
import RankCount

/-!
Count the power and matrix rounds together. Each last mixture may choose
its own adaptive rank plan. The comparison on the same fixed matrix is
assumed exact. The bounds exclude any commitment, Fiat–Shamir transform,
prior wallet prefix and recursive composition.
-/
namespace RankGame
open Setup Lean.Grind RankTwo.Transpose.DegreeCount RoundCount PadRounds
open scoped Classical

variable {K : Type} [Field K]
variable (d : Alphabet K) (seen claimed : Vec K 13)
abbrev End (K : Type) := Vec K 15 → Plan K 4

def delta (l : PowerGame.Last K) (z : K) (r : Vec K 15) : K :=
  PowerGame.shift l z + JointQuery.linear 15 (JointQuery.entries l.x l.y seen) r -
    JointQuery.linear 15 (JointQuery.entries l.a l.b claimed) r

noncomputable def last (l : PowerGame.Last K) (z : K) (k : End K) :=
  over (fun r => RankCount.matchesAt d 4 (k r) (delta seen claimed l z r)) (grid d 15)

/-- A zero discrepancy allows every continuation. Otherwise at most the
four-round conditional count remains for this particular mixture. -/
theorem terminal (l : PowerGame.Last K) (z : K) (k : End K) :
    last d seen claimed l z k * q d ≤
      q d ^ 15 * (8 * q d ^ 4) + PowerGame.lastCount d seen claimed l z * q d ^ 5 := by
  have bound (s : List (Vec K 15)) :
      over (fun r => RankCount.matchesAt d 4 (k r) (delta seen claimed l z r)) s * q d ≤
      s.length * (8 * q d ^ 4) + s.countP (fun r => decide (JointQuery.equation 15
        (PowerGame.shift l z) (JointQuery.entries l.x l.y seen)
          (JointQuery.entries l.a l.b claimed) r)) * q d ^ 5 := by
    induction s with
    | nil => simp [over]
    | cons r rs ih =>
      rw [over,List.length_cons,List.countP_cons,Nat.succ_mul,Nat.add_mul,Nat.add_mul]
      by_cases h : delta seen claimed l z r = 0
      · have cap := Nat.mul_le_mul_right (q d)
          (RankCount.all d 4 (k r) (delta seen claimed l z r))
        rw [← Nat.pow_succ,show Nat.succ 4 = 5 by rfl] at cap
        have eq : JointQuery.equation 15 (PowerGame.shift l z)
            (JointQuery.entries l.x l.y seen) (JointQuery.entries l.a l.b claimed) r := by
          unfold JointQuery.equation
          unfold delta at h
          grind
        simp only [eq,decide_true,if_true]
        omega
      · have b := RankCount.rank16_bound d (k r) _ h
        omega
  have b := bound (grid d 15)
  rw [grid_size] at b
  exact b

private theorem sum {A : Type} (s : List A) (u v : A → Nat) (a b c : Nat)
    (each : ∀ i, u i * a ≤ b + v i * c) :
    over u s * a ≤ s.length*b + over v s * c := by
  induction s with
  | nil => simp [over]
  | cons i is ih =>
    rw [over,over,List.length_cons,Nat.succ_mul,Nat.add_mul,Nat.add_mul]
    have := each i
    omega

noncomputable def wins : (n : Nat) → Plan K n → K → (Vec K n → PowerGame.Last K) →
    (Vec K n → End K) → Nat
  | 0, .done, z, e, k => last d seen claimed (e ()) z (k ())
  | n+1, .ask p cont, z, e, k =>
    over (fun r => wins n (cont r) (foldAt z p r) (fun xs => e (r,xs))
      (fun xs => k (r,xs))) d.elems

theorem rounds (n : Nat) (p : Plan K n) (z : K) (e : Vec K n → PowerGame.Last K)
    (k : Vec K n → End K) :
    wins d seen claimed n p z e k * q d ≤
      q d ^ n * (q d ^ 15 * (8 * q d ^ 4)) +
        PowerGame.wins d seen claimed n p z e * q d ^ 5 := by
  induction n generalizing z with
  | zero =>
    cases p
    rw [wins,PowerGame.wins,Nat.pow_zero,Nat.one_mul]
    exact terminal d seen claimed _ _ _
  | succ n ih =>
    cases p with
    | ask a cont =>
      rw [wins,PowerGame.wins,Nat.pow_succ,Nat.mul_comm (q d ^ n),Nat.mul_assoc]
      exact sum d.elems _ _ _ _ _ (fun r =>
        ih (cont r) (foldAt z a r) (fun xs => e (r,xs)) (fun xs => k (r,xs)))

abbrev Tail (K : Type) := K → Vec K 34 → Vec K 33 → End K
variable (f : Bits 34 → PowerCount.Slot K) (p : PowerGame.Session K)
  (e : PowerGame.Endings K) (k : Tail K)

noncomputable def per (t : K) (r : Vec K 34) :=
  wins d seen claimed 33 (p t r) (mle 34 (PowerCount.table 34 f t) r) (e t r) (k t r)

noncomputable def total :=
  over (fun t => over (per d seen claimed f p e k t) (grid d 34)) d.elems

theorem composition (b : Nat)
    (prev : PowerGame.totalWins d seen claimed f p e * q d ≤ b * q d ^ 83) :
    total d seen claimed f p e k * q d ≤ (8+b) * q d ^ 87 := by
  have inner (t : K) := sum (grid d 34) (per d seen claimed f p e k t)
    (PowerGame.per d seen claimed f p e t) (q d)
    (q d ^ 33 * (q d ^ 15 * (8 * q d ^ 4))) (q d ^ 5)
    (fun r => rounds d seen claimed 33 (p t r) _ (e t r) (k t r))
  have h := sum d.elems (fun t => over (per d seen claimed f p e k t) (grid d 34))
    (fun t => over (PowerGame.per d seen claimed f p e t) (grid d 34)) (q d) _ _ inner
  rw [grid_size] at h
  change total d seen claimed f p e k * q d ≤
    q d * (q d ^ 34 * (q d ^ 33 * (q d ^ 15 * (8 * q d ^ 4)))) +
      PowerGame.totalWins d seen claimed f p e * q d ^ 5 at h
  have first : q d * (q d ^ 34 * (q d ^ 33 * (q d ^ 15 * (8 * q d ^ 4)))) =
      8 * q d ^ 87 := by
    rw [Nat.mul_left_comm (q d ^ 15) 8,Nat.mul_left_comm (q d ^ 33) 8,
      Nat.mul_left_comm (q d ^ 34) 8,Nat.mul_left_comm (q d) 8,
      ← Nat.pow_add,← Nat.pow_add,← Nat.pow_add,← Nat.pow_succ']
  rw [first] at h
  have endBound := Nat.mul_le_mul_right (q d ^ 4) prev
  rw [Nat.mul_assoc,Nat.mul_assoc b,← Nat.pow_add,← Nat.pow_succ'] at endBound
  rw [Nat.add_mul]
  exact Nat.le_trans h (Nat.add_le_add_left endBound _)

theorem substitution (odd : (2:K) ≠ 0) (i : Bits 34) (bad : ¬ PowerCount.legal (f i)) :
    total d seen claimed f p e k * q d ≤ 114 * q d ^ 87 :=
  composition d seen claimed f p e k 106 (PowerGame.substitution d seen claimed f p e odd i bad)

theorem statement (ne : seen ≠ claimed) :
    total d seen claimed f p e k * q d ≤ 9 * q d ^ 87 :=
  composition d seen claimed f p e k 1 (by
    rw [Nat.one_mul]
    exact PowerGame.statement d seen claimed f p e ne)

open PowerGame (order)
theorem retained :
    114 * order^87 ≤ 115 * (order-2)^87 ∧ 9 * order^87 ≤ 10 * (order-2)^87 := by
  decide +kernel

#print axioms terminal
#print axioms rounds
#print axioms composition
#print axioms substitution
#print axioms statement
#print axioms retained
end RankGame
