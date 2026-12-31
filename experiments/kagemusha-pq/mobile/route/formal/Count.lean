import Std

/-! Finite averages in integer form, with no rounding or probabilistic primitives. -/
namespace Hider
variable {α β : Type}

def total (l : List α) (f : α → Int) : Int :=
  match l with
  | [] => 0
  | a :: t => f a + total t f

def size (l : List α) : Int := l.length

theorem sz (l : List α) : 0 ≤ size l := Int.natCast_nonneg _

theorem const (l : List α) (b : Int) : total l (fun _ => b) = size l * b := by
  induction l with
  | nil => simp [total,size]
  | cons a t ih => simp only [total, ih, size, List.length_cons, Int.natCast_add]; grind

theorem lin (l : List α) (f g : α → Int) (a b : Int) :
    total l (fun i => a * f i + b * g i) = a * total l f + b * total l g := by
  induction l with
  | nil => simp [total]
  | cons i t ih => simp only [total, ih]; grind

theorem scale (l : List α) (f : α → Int) (a : Int) :
    total l (fun i => a * f i) = a * total l f := by
  simpa using lin l f f a 0

theorem add (l : List α) (f g : α → Int) :
    total l (fun i => f i + g i) = total l f + total l g := by
  simpa using lin l f g 1 1

theorem swap (l : List α) (k : List β) (f : α → β → Int) :
    total l (fun i => total k (f i)) = total k (fun j => total l (fun i => f i j)) := by
  induction l with
  | nil => simp [total, const]
  | cons a t ih => simp only [total,ih,add]

theorem mono (l : List α) (f g : α → Int) (h : ∀ i, f i ≤ g i) :
    total l f ≤ total l g := by
  induction l with
  | nil => exact Int.le_refl _
  | cons a t ih => exact Int.add_le_add (h a) ih

theorem nn (l : List α) (f : α → Int) (h : ∀ i, 0 ≤ f i) : 0 ≤ total l f := by
  simpa [const] using mono l (fun _ => 0) f h

theorem sum_eq (l : List α) {f g : α → Int} (h : ∀ i, f i = g i) :
    total l f = total l g := congrArg (total l) (funext h)

theorem sq (a : Int) : 0 ≤ a*a := by
  by_cases h : 0 ≤ a
  · exact Int.mul_nonneg h h
  · exact Int.mul_nonneg_of_nonpos_of_nonpos (by omega) (by omega)

theorem cauchy (l : List α) (f : α → Int) :
    total l f * total l f ≤ size l * total l (fun i => f i * f i) := by
  have small (i j : α) : (2*f i)*f j ≤ f i*f i + f j*f j := by
    have a := sq (f i - f j)
    grind
  have bound (i : α) := mono l _ _ (small i)
  have h := mono l _ _ bound
  simp only [scale,add,const] at h
  have eq (i : α) : 2*f i*total l f = (2 * total l f) * f i := by grind
  have eq2 (i : α) : f i * (size l * f i) = size l * (f i*f i) := by grind
  rw [sum_eq l eq, sum_eq l eq2, scale, scale] at h
  clear bound small eq eq2
  grind

def mag (x : Int) : Int := x.natAbs

theorem cs (l : List α) (f : α → Int) :
    total l (fun i => mag (f i)) * total l (fun i => mag (f i)) ≤
    size l * total l (fun i => f i * f i) := by
  have sqmag (x : Int) : mag x * mag x = x*x := by
    unfold mag
    rcases Int.natAbs_eq x with h|h <;> grind
  simpa only [sqmag] using cauchy l (fun i => mag (f i))

theorem times (l : List α) (f : α → Int) (a : Int) :
    total l (fun i => f i * a) = total l f * a := by
  rw [sum_eq l (f := fun i => f i*a) (g := fun i => a*f i) (fun i => Int.mul_comm _ _)]
  rw [scale, Int.mul_comm]

theorem append (l k : List α) (f : α → Int) :
    total (l ++ k) f = total l f + total k f := by
  induction l with
  | nil => simp [total]
  | cons a t ih => simp [total,ih,Int.add_assoc]

def grid (l : List α) (k : List β) := l.flatMap (fun a => k.map (fun b => (a,b)))

theorem map (l : List α) (f : α → β) (g : β → Int) :
    total (l.map f) g = total l (fun a => g (f a)) := by
  induction l with
  | nil => rfl
  | cons a t ih => simp [total,ih]

theorem grid_sum (l : List α) (k : List β) (f : α × β → Int) :
    total (grid l k) f = total l (fun a => total k (fun b => f (a,b))) := by
  induction l with
  | nil => rfl
  | cons a t ih =>
    change total (_ ++ grid t k) f = _
    rw [append, map, ih]
    rfl

theorem grid_size (l : List α) (k : List β) : size (grid l k) = size l * size k := by
  have h := grid_sum l k (fun _ => 1)
  simpa only [const,Int.mul_one] using h

theorem expand (l : List α) (k : List β) (f : α → β → Int) :
    total l (fun i => total k (f i) * total k (f i)) =
      total k (fun a => total k (fun b => total l (fun i => f i a * f i b))) := by
  have h (i : α) : total k (f i) * total k (f i) =
      total k (fun a => total k (fun b => f i a * f i b)) := by
    simp only [scale,times]
  rw [sum_eq l h,swap]
  apply sum_eq
  intro a
  rw [swap]

def hit [DecidableEq α] (x y : α) : Int := if x = y then 1 else 0
def full [DecidableEq α] (l : List α) := ∀ x, total l (hit x) = 1

theorem point [DecidableEq α] (l : List α) (h : full l) (x : α) (f : α → Int) :
    total l (fun i => hit x i * f i) = f x := by
  have p (i : α) : hit x i * f i = hit x i * f x := by
    unfold hit
    split <;> simp_all
  rw [sum_eq l p, times, h, Int.one_mul]

def center [DecidableEq α] (l : List α) (x i : α) := size l * hit x i - 1

theorem mean_zero [DecidableEq α] (l : List α) (h : full l) (x : α) :
    total l (center l x) = 0 := by
  have p (i : α) : center l x i = size l * hit x i + (-1) := by unfold center; grind
  rw [sum_eq l p,add,scale,h,const]
  grind

theorem cross [DecidableEq α] (l : List α) (h : full l) (x y : α) :
    total l (fun i => center l x i * center l y i) =
      size l * (size l * hit x y - 1) := by
  have p (i : α) : center l x i * center l y i =
      size l * (hit x i * center l y i) + (-1) * center l y i := by unfold center; grind
  rw [sum_eq l p,lin,point l h,mean_zero l h]
  have e : hit y x = hit x y := by unfold hit; simp [eq_comm]
  unfold center
  rw [e]
  grind

end Hider
