import Counts

/-!
A per-column estimate on the joint distribution of the public matrix
and one column image. The collision premise averages over matrices.
-/
namespace Counting
variable {I A Y : Type}

def energy (xs : List I) (f : I → Int) := sum xs (fun i => f i * f i)

theorem centered (xs : List I) (c : I → Int) (m n : Int) :
    sum xs (fun i => (m*c i-n)*(m*c i-n)) =
      (m*m)*energy xs c - (2*m*n)*sum xs c + size xs*(n*n) := by
  have h : ∀ i, (m*c i-n)*(m*c i-n) =
      (m*m)*(c i*c i) - (2*m*n)*c i + n*n := by intro i;grind
  simp only [h,energy,add,sub,scale,const]
  grind

/-- The collision assumption is cleared of denominators. In this
    equation C = sum c² counts ordered pairs including the diagonal. -/
def Collision (xs : List I) (c : I → Int) (a m n : Int) :=
  m * energy xs c ≤ a * (m*n + n*n - n)

theorem aggregate (xs : List I) (c : I → Int) (a m n : Int)
    (sx : size xs = a*m) (mm : 0 ≤ m) (count : sum xs c = a*n)
    (collision : Collision xs c a m n) :
    dist xs (fun i => m*c i) (fun _ => n) * dist xs (fun i => m*c i) (fun _ => n)
      ≤ (a*m)*(a*m)*n*(m-1) := by
  have base := distSquare xs (fun i => m*c i) (fun _ => n)
  rw [centered,count] at base
  have h : m*(m*energy xs c) ≤ m*(a*(m*n+n*n-n)) :=
    Int.mul_le_mul_of_nonneg_left collision mm
  have gap : (m*m)*energy xs c - 2*m*n*(a*n) + size xs*(n*n) ≤ (a*m)*n*(m-1) := by
    rw [sx]
    grind
  have bound := Int.mul_le_mul_of_nonneg_left gap (sizeNN xs)
  exact Int.le_trans base (Int.le_trans bound (by rw [sx];grind))

/-- With R² (M−1) ≤ N this bounds normalized L1 by 1/R. -/
theorem normalized (xs : List I) (c : I → Int) (a m n R : Int)
    (sx : size xs = a*m) (aa : 0 ≤ a) (mm : 0 ≤ m) (nn : 0 ≤ n)
    (count : sum xs c = a*n) (collision : Collision xs c a m n)
    (ratio : R*R*(m-1) ≤ n) :
    R * dist xs (fun i => m*c i) (fun _ => n) ≤ a*(m*n) := by
  have h := aggregate xs c a m n sx mm count collision
  have h₁ := Int.mul_le_mul_of_nonneg_left h (sqNN R)
  have h₂ := Int.mul_le_mul_of_nonneg_left ratio (Int.mul_nonneg (sqNN (a*m)) nn)
  apply unsquare (Int.mul_nonneg aa (Int.mul_nonneg mm nn))
  grind

/-- A family includes the row counts for a public matrix drawn from
    a uniform enumeration. No assertion is made for a particular row. -/
structure Family (mat : List A) (ys : List Y) (n : Int) where
  c : A → Y → Int
  nn : ∀ a y, 0 ≤ c a y
  total : ∀ a, sum ys (c a) = n
  collision : Collision (cross mat ys Prod.mk) (fun p => c p.1 p.2) (size mat) (size ys) n

variable {mat : List A} {ys : List Y} {n : Int}

def weighted (h : Family mat ys n) (a : A) (y : Y) := size ys * h.c a y

theorem weightNN (h : Family mat ys n) (a : A) (y : Y) :
    0 ≤ weighted h a y := Int.mul_nonneg (sizeNN ys) (h.nn _ _)

theorem weightTotal (h : Family mat ys n) (a : A) :
    sum ys (weighted h a) = size ys * n := by
  unfold weighted
  rw [scale,h.total]

theorem perColumn (h : Family mat ys n) (R : Int) (nn : 0 ≤ n)
    (ratio : R*R*(size ys-1) ≤ n) :
    R * sum mat (fun a => dist ys (weighted h a) (fun _ => n))
      ≤ size mat * (size ys * n) := by
  have count : sum (cross mat ys Prod.mk) (fun p => h.c p.1 p.2) = size mat*n := by
    rw [product]
    simp only [h.total,const]
  have result := normalized _ _ (size mat) (size ys) n R (crossSize mat ys Prod.mk)
    (sizeNN mat) (sizeNN ys) nn count h.collision ratio
  unfold dist at *
  rw [product] at result
  exact result

#print axioms centered
#print axioms aggregate
#print axioms normalized
#print axioms weightNN
#print axioms weightTotal
#print axioms perColumn
end Counting
