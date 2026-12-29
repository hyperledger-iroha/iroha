import Std

/-!
Integer sums over finite enumerations. The arithmetic never divides.
We keep common denominators explicit.
-/
namespace Counting
variable {I J K : Type}

def sum (s : List I) (f : I → Int) : Int :=
  match s with
  | [] => 0
  | i :: is => f i + sum is f

def size (s : List I) : Int := s.length

theorem sizeNN (s : List I) : 0 ≤ size s := Int.natCast_nonneg _

theorem cong (s : List I) {f g : I → Int} (e : ∀ i, f i = g i) :
    sum s f = sum s g := congrArg (sum s) (funext e)

theorem const (s : List I) (a : Int) : sum s (fun _ => a) = size s * a := by
  induction s with
  | nil => simp [size,sum]
  | cons i is ih =>
    rw [sum,ih]
    simp only [size,List.length_cons,Int.natCast_add]
    grind

theorem add (s : List I) (f g : I → Int) :
    sum s (fun i => f i + g i) = sum s f + sum s g := by
  induction s with
  | nil => rfl
  | cons i is ih => simp only [sum,ih]; omega

theorem sub (s : List I) (f g : I → Int) :
    sum s (fun i => f i - g i) = sum s f - sum s g := by
  induction s with
  | nil => rfl
  | cons i is ih => simp only [sum,ih]; omega

theorem scale (s : List I) (a : Int) (f : I → Int) :
    sum s (fun i => a * f i) = a * sum s f := by
  induction s with
  | nil => simp [sum]
  | cons i is ih => simp only [sum,ih,Int.mul_add]

theorem scaleRight (s : List I) (a : Int) (f : I → Int) :
    sum s (fun i => f i * a) = sum s f * a := by
  simp only [Int.mul_comm _ a,scale]

theorem mono (s : List I) {f g : I → Int} (h : ∀ i, f i ≤ g i) :
    sum s f ≤ sum s g := by
  induction s with
  | nil => exact Int.le_refl _
  | cons i is ih => exact Int.add_le_add (h i) ih

theorem swap (s : List I) (t : List J) (f : I → J → Int) :
    sum s (fun i => sum t (f i)) = sum t (fun j => sum s (fun i => f i j)) := by
  induction s with
  | nil => simp only [sum,const,Int.mul_zero]
  | cons i is ih =>
    simp only [sum,ih]
    exact (add t (f i) (fun j => sum is (fun k => f k j))).symm

theorem mapped (s : List I) (f : I → J) (g : J → Int) :
    sum (s.map f) g = sum s (fun i => g (f i)) := by
  induction s with
  | nil => rfl
  | cons i is ih => simp only [List.map_cons,sum,ih]

theorem appended (s t : List I) (f : I → Int) :
    sum (s ++ t) f = sum s f + sum t f := by
  induction s with
  | nil => simp [sum]
  | cons i is ih => simp only [List.cons_append,sum,ih];omega

def cross (s : List I) (t : List J) (g : I → J → K) :=
  s.flatMap fun i => t.map (g i)

theorem product (s : List I) (t : List J) (g : I → J → K) (f : K → Int) :
    sum (cross s t g) f = sum s (fun i => sum t (fun j => f (g i j))) := by
  unfold cross
  induction s with
  | nil => rfl
  | cons i is ih => rw [List.flatMap_cons,appended,mapped,ih,sum]

theorem crossSize (s : List I) (t : List J) (g : I → J → K) :
    size (cross s t g) = size s * size t := by
  have h := product s t g (fun _ => 1)
  simp only [const,Int.mul_one] at h
  exact h

def mag (a : Int) := if 0 ≤ a then a else -a

theorem magNN (a : Int) : 0 ≤ mag a := by unfold mag;split <;>omega

theorem magAdd (a b : Int) : mag (a+b) ≤ mag a + mag b := by
  unfold mag
  split <;> split <;> split <;> omega

theorem magScale (a b : Int) (hb : 0 ≤ b) : mag (a*b) = mag a * b := by
  by_cases h : 0 ≤ a
  · simp only [mag,if_pos h,if_pos (Int.mul_nonneg h hb)]
  · have z := Int.mul_nonpos_of_nonpos_of_nonneg (show a ≤ 0 by omega) hb
    simp only [mag,if_neg h,Int.neg_mul]
    split <;> omega

theorem triangle (s : List I) (f : I → Int) :
    mag (sum s f) ≤ sum s (fun i => mag (f i)) := by
  induction s with
  | nil => exact Int.le_refl 0
  | cons i is ih =>
    simp only [sum]
    exact Int.le_trans (magAdd _ _) (Int.add_le_add_left ih _)

theorem magSquare (a : Int) : mag a * mag a = a*a := by
  unfold mag
  split <;> grind

theorem sqNN (a : Int) : 0 ≤ a*a := by
  rw [←magSquare]
  exact Int.mul_nonneg (magNN _) (magNN _)

theorem unsquare {a b : Int} (hb : 0 ≤ b) (h : a*a ≤ b*b) : a ≤ b := by
  by_cases ht : a ≤ b
  · exact ht
  have ba : b < a := by omega
  have h₁ := Int.mul_le_mul_of_nonneg_right (Int.le_of_lt ba) hb
  have h₂ := Int.mul_lt_mul_of_pos_left ba (show 0 < a by omega)
  omega

theorem pairBound (a b : Int) : 2*a*b ≤ a*a + b*b := by
  have h := sqNN (a-b)
  have e : (a-b)*(a-b) = a*a + b*b - 2*a*b := by grind
  omega

theorem cauchy (s : List I) (f : I → Int) :
    sum s f * sum s f ≤ size s * sum s (fun i => f i * f i) := by
  have h : sum s (fun i => sum s (fun j => 2*f i*f j)) ≤
           sum s (fun i => sum s (fun j => f i*f i + f j*f j)) :=
    mono s fun i => mono s fun j => pairBound (f i) (f j)
  simp only [add,const,scale,scaleRight] at h
  grind

def dist (s : List I) (f g : I → Int) := sum s (fun i => mag (f i - g i))

theorem distSquare (s : List I) (f g : I → Int) :
    dist s f g * dist s f g ≤ size s * sum s (fun i => (f i-g i)*(f i-g i)) := by
  have h := cauchy s (fun i => mag (f i-g i))
  simp only [magSquare] at h
  exact h

#print axioms sizeNN
#print axioms cong
#print axioms const
#print axioms add
#print axioms sub
#print axioms scale
#print axioms scaleRight
#print axioms mono
#print axioms swap
#print axioms mapped
#print axioms appended
#print axioms product
#print axioms crossSize
#print axioms magNN
#print axioms magAdd
#print axioms magScale
#print axioms triangle
#print axioms magSquare
#print axioms sqNN
#print axioms unsquare
#print axioms pairBound
#print axioms cauchy
#print axioms distSquare
end Counting
