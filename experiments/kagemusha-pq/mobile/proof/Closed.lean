import Interpolation

/-!
The three stages in the public coverage calculation. The specific bit
widths are 15, 11 and 7, with the same two supplied field challenges at
all points. The model only concerns the scalar calculations.
-/
namespace Coverage
open Lean.Grind
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

def expPower : Nat → F → F
  | 0, x => x
  | i+1, x => let y := expPower i x; y*y

theorem exp_power (i : Nat) (x : F) : expPower i x = x^(2^i) := by
  induction i with
  | zero => rw [expPower, Nat.pow_zero, Semiring.pow_succ, Semiring.pow_zero]; grind
  | succ i ih =>
    rw [expPower, Nat.pow_succ, pow_product]
    rw [ih]
    have two (a : F) : a^2 = a*a := by grind
    rw [two]

inductive Level where
  | original
  | first
  | second

def bits : Level → Nat
  | .original => 15
  | .first => 11
  | .second => 7

def stage (v : Level) (b c : F) (p : Coeff F) : Coeff F :=
  match v with
  | .original => p
  | .first => fold 16 b p
  | .second => fold 16 c (fold 16 b p)

theorem stage_linear (v : Level) (b c s : F) (p q : Coeff F) :
    stage v b c (difference s p q) =
      difference s (stage v b c p) (stage v b c q) := by
  cases v <;> simp only [stage, fold_difference]

def stagePoint (v : Level) (a : F) :=
  match v with
  | .original => a
  | .first => expPower 4 a
  | .second => expPower 4 (expPower 4 a)

variable [DecidableEq F]

/-- The two branches of the scalar series routine. -/
def closed (d : Nat) (a x : F) :=
  if x = a then Nat.cast (2^d) * x^(2^d-1)
  else (expPower d x - expPower d a)/(x-a)

theorem closed_series (d : Nat) (a x : F) : closed d a x = series (2^d) a x := by
  unfold closed
  split
  · next e => rw [e, diagonal]
  · next e => rw [exp_power, exp_power, off_diagonal _ _ _ e]

def multiplier (v : Level) (a b c : F) :=
  match v with
  | .original => 1
  | .first => closed 4 a b
  | .second => closed 4 a b * closed 4 (expPower 4 a) c

def folded (v : Level) (a b c x : F) :=
  multiplier v a b c * closed (bits v) (stagePoint v a) x

/-- No expansion of 32,768 coefficients is needed for any of the stages. -/
theorem folded_formula (v : Level) (a b c x : F) :
    eval (2^bits v) (stage v b c (powers 32768 a)) x = folded v a b c x := by
  cases v with
  | original =>
    simp only [stage, folded, multiplier, stagePoint, bits, closed_series]
    have h : (1:F) * series 32768 a x = series 32768 a x := by grind
    exact h.symm
  | first =>
    simp only [stage, folded, multiplier, stagePoint, bits, closed_series, exp_power]
    exact fold_eval 16 2048 a b x
  | second =>
    simp only [stage, folded, multiplier, stagePoint, bits, closed_series, exp_power]
    exact two_fold_eval 16 128 a b c x

theorem wire_entry (h b c x : F) :
    scale 32768 h * folded .original h b c x = lagrange 32768 h x := by
  rw [← folded_formula]
  rfl

/-- Entry for the polynomial quotient, after zero, one or two folds. -/
theorem folded_entry (v : Level) (h z b c x : F) :
    eval (2^bits v) (stage v b c (divided 32768 h z)) x =
      scale 32768 h / (z-h) * (folded v z b c x - folded v h b c x) := by
  rw [divided, stage_linear, eval_difference, folded_formula, folded_formula]

/-- The quantity passed into the first fold is a polynomial quotient of
the requested Lagrange column. At x=z this is a multiplication identity. -/
theorem before_folds (h z b c x : F) (distinct : z ≠ h) :
    (x-z) * (scale 32768 h / (z-h) *
        (folded .original z b c x - folded .original h b c x)) =
      lagrange 32768 h x - lagrange 32768 h z := by
  rw [← folded_entry]
  exact quotient_identity 32768 h z x distinct

/-- A complete first-coset interpolation agrees with the first folded entry. -/
theorem first_interpolation (h z b c y : F) (q : Coeff F) (nodes : List F)
    (count : nodes.length = 16) (distinct : nodes.Nodup)
    (coset : ∀ x, x ∈ nodes → x^16 = y)
    (agrees : ∀ x, x ∈ nodes → eval 16 q x = eval 32768 (divided 32768 h z) x) :
    eval 16 q b =
      scale 32768 h / (z-h) * (folded .first z b c y - folded .first h b c y) := by
  rw [← folded_entry]
  exact interpolation 16 2048 (divided 32768 h z) q nodes y b count distinct coset agrees

/-- A complete second-coset interpolation agrees with the 128-coefficient tail. -/
theorem second_interpolation (h z b c y : F) (q : Coeff F) (nodes : List F)
    (count : nodes.length = 16) (distinct : nodes.Nodup)
    (coset : ∀ x, x ∈ nodes → x^16 = y)
    (agrees : ∀ x, x ∈ nodes → eval 16 q x =
      eval 2048 (fold 16 b (divided 32768 h z)) x) :
    eval 16 q c =
      scale 32768 h / (z-h) * (folded .second z b c y - folded .second h b c y) := by
  rw [← folded_entry]
  exact interpolation 16 128 (fold 16 b (divided 32768 h z)) q nodes y c count distinct coset agrees

/-- Any 128 distinct samples determine the second folded evaluation at
all points. Which samples a decoder actually acquires is a separate matter. -/
theorem tail_interpolation (h z b c y : F) (q : Coeff F) (nodes : List F)
    (count : nodes.length = 128) (distinct : nodes.Nodup)
    (agrees : ∀ x, x ∈ nodes → eval 128 q x =
      scale 32768 h / (z-h) * (folded .second z b c x - folded .second h b c x)) :
    eval 128 q y =
      scale 32768 h / (z-h) * (folded .second z b c y - folded .second h b c y) := by
  let p := stage .second b c (divided 32768 h z)
  have e : ∀ x, x ∈ nodes → eval nodes.length q x = eval nodes.length p x := by
    intro x hx
    rw [count, agrees x hx]
    exact (folded_entry .second h z b c x).symm
  have u := unique nodes q p distinct e y
  rw [count] at u
  exact u.trans (folded_entry .second h z b c y)

end Coverage
