import FixedLine

/-!
A degree-five identity for one seventh-power substitution. At a fixed
input, four claimed power words are combined into a single product of two
linear forms and a linear output. No division by the input is needed.
The row weight is independent of the coefficient variable. The statements
below use exact equality in a field, with no hash or commitment assumption.
-/
namespace FourPowers
open Setup Lean.Grind RankTwo.Rows
open scoped Classical

variable {K : Type} [Field K]

/-- The postcommitment row weight multiplies just the first factor. -/
def left (e t x u v : K) := e * (t^2 * x + t*u + v)

def right (t x v w : K) := 2*t^3*x - t*v + w

def target (e t u v w z : K) := e * (2*t^5*u + 2*t^4*v + t^3*w + z)

def residual (e t x u v w z : K) :=
  left e t x u v * right t x v w - target e t u v w z

def coeffs (x u v w z : K) :=
  [v*w-z, u*w-v*v, x*w-u*v, x*v-w, 2*(x*u-v), 2*(x*x-u)]

def valid (x u v w z : K) := u = x^2 ∧ v = x^3 ∧ w = x^4 ∧ z = x^7

theorem expansion (e t x u v w z : K) :
    residual e t x u v w z = e * horner t (coeffs x u v w z) := by
  unfold residual left right target coeffs
  simp only [horner]
  grind

theorem coefficients (h : (2:K) ≠ 0) (x u v w z : K) :
    coeffs x u v w z = [0,0,0,0,0,0] ↔ valid x u v w z := by
  unfold coeffs valid
  simp only [List.cons.injEq]
  constructor
  · intro hc
    have hu : u = x^2 := by grind
    have hv : v = x^3 := by grind
    have hw : w = x^4 := by grind
    grind
  · intro hv
    grind

theorem honest (e t x : K) : residual e t x (x^2) (x^3) (x^4) (x^7) = 0 := by
  rw [expansion]
  simp only [coeffs,horner]
  grind

/-- The same fixed powers and nonzero weight are used at all six points. -/
theorem unique (h : (2:K) ≠ 0) (e x u v w z : K) (nz : e ≠ 0)
    (points : List K) (len : points.length = 6) (nd : points.Nodup)
    (pass : ∀ t ∈ points, residual e t x u v w z = 0) :
    valid x u v w z := by
  apply (coefficients h x u v w z).mp
  refine fixed_points points (coeffs x u v w z) [0,0,0,0,0,0] ?_ ?_ nd ?_
  · simp [coeffs,len]
  · simp [len]
  · intro t ht
    have eq := pass t ht
    rw [expansion] at eq
    have zero : horner t (coeffs x u v w z) = 0 := by grind
    rw [zero]
    simp only [horner]
    grind

/-- Count root choices on a duplicate-free list for fixed row data. -/
theorem five (h : (2:K) ≠ 0) (e x u v w z : K) (nz : e ≠ 0)
    (bad : ¬ valid x u v w z) (s : List K) (nd : s.Nodup) :
    s.countP (fun t => decide (residual e t x u v w z = 0)) ≤ 5 := by
  let good := fun t => decide (residual e t x u v w z = 0)
  rw [List.countP_eq_length_filter]
  change (s.filter good).length ≤ 5
  by_cases le : (s.filter good).length ≤ 5
  · exact le
  have many : 6 ≤ (s.filter good).length := by omega
  let xs := (s.filter good).take 6
  have len : xs.length = 6 := by simp [xs, List.length_take, Nat.min_eq_left many]
  have clean : xs.Nodup := (nd.filter good).take
  apply False.elim
  apply bad
  refine unique h e x u v w z nz xs len clean ?_
  intro t ht
  exact of_decide_eq_true (List.mem_filter.mp (List.mem_of_mem_take ht)).2

#print axioms expansion
#print axioms coefficients
#print axioms honest
#print axioms unique
#print axioms five
end FourPowers
