import JointQuery
import PowerCount

/-!
Interactive composition for the power transcript only. The two tables and
their unweighted root and leaf values are fixed before all draws. The last
equation is checked on those very tables. This assumes authenticated access.
No computational binding, extraction, Fiat–Shamir or quantum claim.
-/
namespace PowerGame
open Setup Lean.Grind RankTwo.Transpose.DegreeCount RoundCount PadRounds
open scoped Classical

/-- At a given history, the true and sent U values and true V values.
    The other endpoint words appear only in the residual z. -/
structure Last (K : Type) where
  x : K
  y : K
  a : K
  b : K
  v : K
  w : K

variable {K : Type} [Field K]
variable (d : Alphabet K) (seen claimed : Vec K 13)

def shift (l : Last K) (z : K) :=
  z + (l.a-l.x)*l.v + (l.b-l.y)*l.w

theorem residual (l : Last K) (t m next : K) :
    shift l (l.x*l.v + l.y*l.w - t + m - next) =
      m - t + l.a*l.v + l.b*l.w - next := by
  unfold shift
  grind

noncomputable def lastCount (l : Last K) (z : K) :=
  JointQuery.matchesAt d 15 (shift l z)
    (JointQuery.entries l.x l.y seen) (JointQuery.entries l.a l.b claimed)

theorem endpoint (l : Last K) (z : K) (bad : z ≠ 0 ∨ seen ≠ claimed) :
    lastCount d seen claimed l z * q d ≤ q d ^ 15 := by
  apply JointQuery.bound
  by_cases h : (l.x,l.y,seen) = (l.a,l.b,claimed)
  · have same : l.x = l.a ∧ l.y = l.b ∧ seen = claimed :=
      Prod.mk.inj h |>.imp_right Prod.mk.inj
    left
    unfold shift
    grind
  · exact Or.inr h

/-- Sum arbitrary per-prefix upper bounds. -/
private theorem sum {A : Type} (s : List A) (f g : A → Nat) (c u v : Nat)
    (each : ∀ i, f i * c ≤ u + g i * v) :
    over f s * c ≤ s.length*u + over g s * v := by
  induction s with
  | nil => simp [over]
  | cons i is ih =>
    rw [over,over,List.length_cons,Nat.succ_mul,Nat.add_mul,Nat.add_mul]
    have := each i
    omega

noncomputable def wins : (n : Nat) → Plan K n → K → (Vec K n → Last K) → Nat
  | 0, .done, z, e => lastCount d seen claimed (e ()) z
  | n+1, .ask p rest, z, e =>
    over (fun r => wins n (rest r) (foldAt z p r) (fun xs => e (r,xs))) d.elems

/-- Each terminal history may choose different U claims, but must choose
both before its 15 independent draws. -/
theorem reduce (n : Nat) (p : Plan K n) (z : K) (e : Vec K n → Last K) :
    wins d seen claimed n p z e * q d ≤
      q d ^ n * q d ^ 15 + matchesAt d n p z * q d ^ 16 := by
  induction n generalizing z with
  | zero =>
    cases p
    rw [wins,matchesAt,Nat.pow_zero,Nat.one_mul]
    by_cases h : z = 0
    · rw [if_pos h,Nat.one_mul]
      have cap : lastCount d seen claimed (e ()) z ≤ q d ^ 15 := by
        rw [lastCount,JointQuery.matchesAt,← grid_size]
        exact List.countP_le_length
      apply Nat.le_trans (Nat.mul_le_mul_right _ cap)
      rw [Nat.pow_succ (q d) 15]
      omega
    · rw [if_neg h,Nat.zero_mul,Nat.add_zero]
      exact endpoint d seen claimed _ z (.inl h)
  | succ n ih =>
    cases p with
    | ask a k =>
      rw [wins,matchesAt,Nat.pow_succ,Nat.mul_comm (q d ^ n),Nat.mul_assoc]
      exact sum d.elems _ _ _ _ _ (fun r =>
        ih (k r) (foldAt z a r) (fun xs => e (r,xs)))

theorem fixedMismatch (ne : seen ≠ claimed)
    (n : Nat) (p : Plan K n) (z : K) (e : Vec K n → Last K) :
    wins d seen claimed n p z e * q d ≤ q d ^ n * q d ^ 15 := by
  induction n generalizing z with
  | zero =>
    cases p
    rw [wins,Nat.pow_zero,Nat.one_mul]
    exact endpoint d seen claimed _ z (.inr ne)
  | succ n ih =>
    cases p with
    | ask a k =>
      rw [wins,Nat.pow_succ,Nat.mul_comm (q d ^ n),Nat.mul_assoc]
      have h := sum d.elems
        (fun r => wins d seen claimed n (k r) (foldAt z a r) (fun xs => e (r,xs)))
        (fun _ => 0) (q d) (q d^n*q d^15) 0 (by
          intro r
          rw [Nat.mul_zero,Nat.add_zero]
          exact ih _ _ _)
      rw [Nat.mul_zero,Nat.add_zero] at h
      exact h

#print axioms reduce
#print axioms fixedMismatch

theorem adaptive (p : Plan K 33) (z : K) (e : Vec K 33 → Last K) :
    wins d seen claimed 33 p z e * q d ≤
      67 * q d ^ 48 + (if z = 0 then 1 else 0) * q d ^ 49 := by
  have rounds : matchesAt d 33 p z * q d ≤
      66 * q d ^ 33 + (if z = 0 then 1 else 0) * q d ^ 34 := by
    by_cases h : z = 0
    · rw [if_pos h,Nat.one_mul,Nat.pow_succ (q d) 33]
      have := Nat.mul_le_mul_right (q d) (RoundCount.all d 33 p z)
      omega
    · rw [if_neg h,Nat.zero_mul,Nat.add_zero]
      exact PowerFold.rounds33 d p z h
  refine Nat.le_trans (reduce d seen claimed 33 p z e) ?_
  have bound := Nat.mul_le_mul_right (q d ^ 15) rounds
  rw [Nat.add_mul, Nat.mul_assoc (matchesAt _ _ _ _), Nat.mul_assoc 66,
      Nat.mul_assoc (if z = 0 then 1 else 0),← Nat.pow_add,← Nat.pow_add,
      ← Nat.pow_succ'] at bound
  rw [← Nat.pow_add,show 33+15=48 by rfl]
  change matchesAt d 33 p z * q d ^ 16 ≤ 66 * q d ^ 48 +
      (if z = 0 then 1 else 0) * q d ^ 49 at bound
  omega

abbrev Session (K : Type) := K → Vec K 34 → Plan K 33
abbrev Endings (K : Type) := K → Vec K 34 → Vec K 33 → Last K
variable (f : Bits 34 → PowerCount.Slot K) (p : Session K) (e : Endings K)

noncomputable def per (t : K) (r : Vec K 34) :=
  wins d seen claimed 33 (p t r) (mle 34 (PowerCount.table 34 f t) r) (e t r)

noncomputable def totalWins :=
  over (fun t => over (per d seen claimed f p e t) (grid d 34)) d.elems

private theorem listBound (t : K) :
    over (per d seen claimed f p e t) (grid d 34) * q d ≤
      67 * q d ^ 82 + zerosOn d 34 (PowerCount.table 34 f t) * q d ^ 49 := by
  let ok := fun r => decide (mle 34 (PowerCount.table 34 f t) r = 0)
  have overList (l : List (Vec K 34)) :
      over (per d seen claimed f p e t) l * q d ≤
      l.length * (67 * q d ^ 48) + l.countP ok * q d ^ 49 := by
    induction l with
    | nil => simp [over]
    | cons r rs ih =>
      rw [over,List.length_cons,List.countP_cons,Nat.succ_mul,Nat.add_mul,Nat.add_mul]
      have b := adaptive d seen claimed (p t r)
        (mle 34 (PowerCount.table 34 f t) r) (e t r)
      simp only [per,ok,decide_eq_true_eq] at *
      omega
  have h := overList (grid d 34)
  rw [grid_size,Nat.mul_left_comm,← Nat.pow_add] at h
  exact h

theorem substitution (odd : (2:K) ≠ 0) (i : Bits 34) (bad : ¬ PowerCount.legal (f i)) :
    totalWins d seen claimed f p e * q d ≤ 106 * q d ^ 83 := by
  have h := sum d.elems
    (fun t => over (per d seen claimed f p e t) (grid d 34))
    (fun t => zerosOn d 34 (PowerCount.table 34 f t)) (q d)
    (67 * q d ^ 82) (q d ^ 49) (listBound d seen claimed f p e)
  have badPrefix := Nat.mul_le_mul_right (q d ^ 48)
    (PowerCount.allAddresses d odd f i bad)
  rw [Nat.mul_assoc,Nat.mul_assoc 39,← Nat.pow_add,← Nat.pow_succ'] at badPrefix
  change totalWins d seen claimed f p e * q d ≤
    q d * (67 * q d ^ 82) + PowerCount.matchesOn d 34 f * q d ^ 49 at h
  rw [Nat.mul_left_comm,← Nat.pow_succ',show Nat.succ 82 = 83 by rfl] at h
  change PowerCount.matchesOn d 34 f * q d ^ 49 ≤ 39 * q d ^ 83 at badPrefix
  omega

theorem statement (ne : seen ≠ claimed) :
    totalWins d seen claimed f p e * q d ≤ q d ^ 83 := by
  have inner (t : K) :
      over (per d seen claimed f p e t) (grid d 34) * q d ≤ q d ^ 82 + 0 * 0 := by
    have h := sum (grid d 34) (per d seen claimed f p e t) (fun _ => 0) (q d)
      (q d ^ 33 * q d ^ 15) 0 (by
        intro r
        rw [Nat.mul_zero,Nat.add_zero]
        exact fixedMismatch d seen claimed ne _ _ _ _)
    rw [grid_size,← Nat.pow_add,← Nat.pow_add,Nat.mul_zero] at h
    exact h
  have h := sum d.elems (fun t => over (per d seen claimed f p e t) (grid d 34))
    (fun _ => 0) (q d) (q d ^ 82) 0 inner
  rw [Nat.mul_zero,Nat.add_zero] at h
  rw [show 83 = Nat.succ 82 by rfl,Nat.pow_succ']
  exact h

/-- Numerical overhead for conditioning on all 83 draws avoiding 0 and 1.
A restricted match set is a subset of the unrestricted one. -/
def order : Nat := (0xffffffff00000001)^2
theorem retained : 2 < order ∧ 106 * order^83 ≤ 107 * (order-2)^83 := by
  decide +kernel

#print axioms residual
#print axioms adaptive
#print axioms substitution
#print axioms statement
#print axioms retained
end PowerGame
