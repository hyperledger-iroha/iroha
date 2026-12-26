import Std

/-!
Fixed-challenge identities for a padded column sumcheck. Index zero in
each adjacent pair is the low bit. The initial mask coordinate is summed
out by a zero weight. Every later round reports g(0) and the coefficient
of X². The correction hypothesis concerns all fifteen reports together.
-/
namespace Padding
open Lean.Grind

abbrev Vec (F : Type u) (n : Nat) := Fin n → F
abbrev Row (F : Type u) := Vec F 128
abbrev Mask (F : Type u) := Vec F 36
abbrev Placement (F : Type u) := Row (Mask F)
abbrev Report := Option (Fin 7 × Bool)
abbrev View (F : Type u) := Report → F

variable {F : Type u} [CommRing F] {n : Nat}

def total : (n : Nat) → Vec F n → F
  | 0, _ => 0
  | k+1, f => total k (fun i => f i.castSucc) + f (Fin.last k)

theorem total_add (x y : Vec F n) :
    total n (fun i => x i + y i) = total n x + total n y := by
  induction n with
  | zero => simp only [total]; grind
  | succ k ih =>
    simp only [total]
    rw [ih (fun i => x i.castSucc) (fun i => y i.castSucc)]
    grind

theorem total_scale (s : F) (x : Vec F n) :
    total n (fun i => s * x i) = s * total n x := by
  induction n with
  | zero => simp only [total]; grind
  | succ k ih =>
    simp only [total]
    rw [ih (fun i => x i.castSucc)]
    grind

theorem total_swap {m : Nat} (x : Fin n → Fin m → F) :
    total n (fun i => total m (x i)) = total m (fun j => total n (fun i => x i j)) := by
  induction n with
  | zero =>
    simp only [total]
    clear x
    induction m with
    | zero => rfl
    | succ k ih => rw [total, ← ih]; grind
  | succ k ih =>
    simp only [total]
    rw [ih (fun i => x i.castSucc), total_add]

def dot (w y : Vec F n) := total n (fun i => w i * y i)
def plus (x y : Vec F n) : Vec F n := fun i => x i + y i
def mix (t : F) (x y : Vec F n) : Vec F n := fun i => (1 - t) * x i + t * y i
def zeros : Vec F n := fun _ => 0

theorem dot_add (w x y : Vec F n) : dot w (plus x y) = dot w x + dot w y := by
  unfold dot plus
  rw [← total_add]
  apply congrArg (total n)
  funext i
  grind

def aggregate (a : Vec F 10) (weights : Vec (Row F) 10) : Row F :=
  fun i => dot a (fun j => weights j i)

/-- The aggregate claim combines ten weighted targets in their original order. -/
theorem aggregate_claim (a : Vec F 10) (weights : Vec (Row F) 10) (y : Row F) :
    dot (aggregate a weights) y = dot a (fun j => dot (weights j) y) := by
  unfold dot aggregate
  unfold dot
  calc
    _ = total 128 (fun i => total 10 (fun j => a j * (weights j i * y i))) := by
      apply congrArg (total 128)
      funext i
      rw [CommRing.mul_comm, ← total_scale]
      apply congrArg (total 10)
      funext j
      grind
    _ = _ := by
      rw [total_swap (fun i j => a j * (weights j i * y i))]
      simp only [total_scale]

/-- Dot of interleaved (W,0) against (Y,M), before the first fold. -/
def initial (w y m : Vec F n) := total n (fun i => w i * y i + 0 * m i)

theorem initial_claim (w y m : Vec F n) : initial w y m = dot w y := by
  unfold initial dot
  apply congrArg (total n)
  funext i
  grind

def first (t : F) (w y m : Vec F n) := dot (mix t w zeros) (mix t y m)

theorem first_coordinate (t : F) (w y m : Vec F n) (i : Fin n) :
    mix t w zeros i * mix t y m i = (1-t) * w i * ((1-t) * y i + t * m i) := by
  unfold mix zeros
  grind

theorem first_sum (t : F) (w y m : Vec F n) :
    first t w y m = (1-t) * ((1-t) * dot w y + t * dot w m) := by
  unfold first dot
  rw [← total_scale, ← total_scale, ← total_add, ← total_scale]
  apply congrArg (total n)
  funext i
  rw [first_coordinate]
  grind

/-- After removing the public factor 1-t, the seven rounds use W itself.
Both identities are polynomial equalities, even at the excluded t = 1. -/
theorem normalized_sum (t : F) (w y m : Vec F n) :
    dot w (mix t y m) = dot w y + t * (dot w m - dot w y) := by
  have eq : dot w (mix t y m) = (1 - t) * dot w y + t * dot w m := by
    unfold dot
    rw [← total_scale, ← total_scale, ← total_add]
    apply congrArg (total n)
    funext i
    unfold mix
    grind
  rw [eq]
  grind

theorem first_factor (t : F) (w y m : Vec F n) :
    first t w y m = (1 - t) * dot w (mix t y m) := by
  rw [first_sum, normalized_sum]
  grind

/-- Even and odd halves are projections onto the low bit of the current row. -/
def low (v : Vec F (2^(n+1))) : Vec F (2^n) :=
  fun i => v ⟨2*i.val, by rw [Nat.pow_succ]; omega⟩
def high (v : Vec F (2^(n+1))) : Vec F (2^n) :=
  fun i => v ⟨2*i.val+1, by rw [Nat.pow_succ]; omega⟩
def diff (v : Vec F (2^(n+1))) : Vec F (2^n) := fun i => high v i - low v i
def fold (t : F) (v : Vec F (2^(n+1))) := mix t (low v) (high v)

/-- g(X) is the dot product after interpolating both factors in one bit.
The two reported coefficients are the constant and quadratic terms. -/
theorem round_polynomial (t : F) (w y : Vec F (2^(n+1))) :
    dot (fold t w) (fold t y) = dot (low w) (low y)
      + t * (dot (diff w) (low y) + dot (low w) (diff y))
      + (t*t) * dot (diff w) (diff y) := by
  unfold dot
  rw [← total_add, ← total_scale, ← total_scale, ← total_add, ← total_add]
  apply congrArg (total (2^n))
  funext i
  unfold fold mix diff
  grind

theorem fold_add (t : F) (x y : Vec F (2^(n+1))) :
    fold t (plus x y) = plus (fold t x) (fold t y) := by
  funext i
  unfold fold mix high low plus
  grind

theorem diff_add (x y : Vec F (2^(n+1))) :
    diff (plus x y) = plus (diff x) (diff y) := by
  funext i
  unfold diff high low plus
  grind

/-- At each fixed challenge, false selects g(0) and true selects [X²]g. -/
def later : (k : Nat) → Vec F k → Vec F (2^k) → Vec F (2^k) → Fin k → Bool → F
  | 0, _, _, _, i => Fin.elim0 i
  | k+1, r, w, y, i => Fin.cases
      (fun quadratic => if quadratic then dot (diff w) (diff y) else dot (low w) (low y))
      (later k (fun j => r j.succ) (fold (r 0) w) (fold (r 0) y)) i

theorem later_add (r : Vec F n) (w x y : Vec F (2^n)) (i : Fin n) (b : Bool) :
    later n r w (plus x y) i b = later n r w x i b + later n r w y i b := by
  induction n with
  | zero => exact Fin.elim0 i
  | succ k ih =>
    cases i using Fin.cases with
    | zero =>
      cases b
      · simp only [later, Fin.cases_zero, Bool.false_eq_true, if_false]
        exact dot_add (low w) (low x) (low y)
      · simp only [later, Fin.cases_zero, if_true, diff_add, dot_add]
    | succ i =>
      simp only [later, Fin.cases_succ, fold_add]
      exact ih _ _ _ _ i

def position (j : Fin 36) : Fin 128 := ⟨(45 * j.val + 17) % 128, by omega⟩

theorem position_injective : Function.Injective position := by
  intro i j eq
  apply Fin.ext
  have h := congrArg Fin.val eq
  change (45*i.val+17)%128 = (45*j.val+17)%128 at h
  have k : (45*i.val+17)/128 = (45*j.val+17)/128 := by omega
  omega

/-- Concrete placement from the cyclic prover. -/
def positions : Placement F := fun i j => if i = position j then 1 else 0

/-- The mask positions are specified by a 128 by 36 matrix. -/
def place (p : Placement F) (m : Mask F) : Row F := fun i => dot (p i) m

theorem place_add (p : Placement F) (x y : Mask F) :
    place p (plus x y) = plus (place p x) (place p y) := by
  funext i
  exact dot_add (p i) x y

/-- The 15 observed values consist of d and two reports in each of seven rounds. -/
def observe (t : F) (r : Vec F 7) (w y m : Row F) : View F
  | none => dot w m
  | some (i, b) => later 7 r w (mix t y m) i b

theorem mix_add (t : F) (x y v u : Vec F n) :
    mix t (plus x y) (plus v u) = plus (mix t x v) (mix t y u) := by
  funext i
  unfold mix plus
  grind

theorem observe_add (t : F) (r : Vec F 7) (w x y v u : Row F) (i : Report) :
    observe t r w (plus x y) (plus v u) i =
      observe t r w x v i + observe t r w y u i := by
  cases i with
  | none => exact dot_add w v u
  | some k =>
    rcases k with ⟨k, b⟩
    simp only [observe, mix_add, later_add]

theorem plus_zero (x : Vec F n) : plus x zeros = x := by
  funext i
  exact AddCommMonoid.add_zero _

theorem zero_plus (x : Vec F n) : plus zeros x = x := by
  funext i
  exact AddCommMonoid.zero_add _

theorem split (t : F) (r : Vec F 7) (w y m : Row F) (i : Report) :
    observe t r w y m i = observe t r w y zeros i + observe t r w zeros m i := by
  rw [← observe_add, plus_zero, zero_plus]

/-- Only this particular difference needs to belong to the joint mask image.
The hypothesis carries no full-rank or surjectivity requirement. -/
def Corrects (p : Placement F) (t : F) (r : Vec F 7) (w y z : Row F) (δ : Mask F) : Prop :=
  ∀ i, observe t r w zeros (place p δ) i =
       observe t r w y zeros i - observe t r w z zeros i

structure Bijection (A : Type u) where
  forward : A → A
  backward : A → A
  left : ∀ x, backward (forward x) = x
  right : ∀ y, forward (backward y) = y

def translate (δ : Mask F) : Bijection (Mask F) where
  forward m := plus m δ
  backward m := fun i => m i - δ i
  left m := by funext i; exact AddCommGroup.add_sub_cancel
  right m := by funext i; exact AddCommGroup.sub_add_cancel

private theorem balance (a b x : F) : a + x = b + (x + (a - b)) := by grind

theorem preserves_view {p : Placement F} {t : F} {r : Vec F 7}
    {w y z : Row F} {δ : Mask F} (correction : Corrects p t r w y z δ) (m : Mask F) :
    observe t r w y (place p m) = observe t r w z (place p ((translate δ).forward m)) := by
  funext i
  change _ = observe t r w z (place p (plus m δ)) i
  rw [place_add, split t r w y, split t r w z,
      ← zero_plus (zeros : Row F), observe_add t r w zeros zeros (place p m) (place p δ)]
  rw [zero_plus, correction i]
  exact balance _ _ _

/-- For witnesses with the same aggregate claim, one translation of all 36
mask coordinates preserves the initial claim, the first polynomial at every
point and the complete fixed-challenge view. -/
theorem mask_bijection (p : Placement F) (t : F) (r : Vec F 7) (w y z : Row F)
    (same : dot w y = dot w z) (image : ∃ δ, Corrects p t r w y z δ) :
    ∃ b : Bijection (Mask F), ∀ m,
      initial w y (place p m) = initial w z (place p (b.forward m)) ∧
      (∀ s : F, first s w y (place p m) = first s w z (place p (b.forward m))) ∧
      observe t r w y (place p m) = observe t r w z (place p (b.forward m)) := by
  obtain ⟨δ, hδ⟩ := image
  refine ⟨translate δ, fun m => ?_⟩
  have h := preserves_view hδ m
  have d : dot w (place p m) = dot w (place p ((translate δ).forward m)) :=
    congrFun h none
  refine ⟨?_, ?_, h⟩
  · rw [initial_claim, initial_claim, same]
  · intro s
    rw [first_sum, first_sum, same, d]

end Padding
