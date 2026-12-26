import NormalizedLine

/-!
The coordinate conversion can use a single product inverse. Forward
recursion records prefix products, backward recursion recovers each
reciprocal and uses 1−1/(1+α) in place of α/(1+α).
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

def denom : Nat → K → K → K → List K
  | 0, _, _, _ => []
  | n+1, z, b, t => (1+(z+t*(b-z))) :: denom n (z*z) (b*b) t

def entries : (n : Nat) → Vec K n → List K
  | 0, _ => []
  | n+1, (x,xs) => x :: entries n xs

def product (init : K) : List K → K
  | [] => init
  | x::xs => product (init*x) xs

def backward (init : K) : List K → K × List K
  | [] => (init⁻¹,[])
  | x::xs =>
    let (r,rs) := backward (init*x) xs
    (r*x, (1-r*init)::rs)

theorem product_denom (n : Nat) (z b t p : K) :
    product p (denom n z b t) = p * normal n z b t := by
  induction n generalizing z b p with
  | zero =>
    change p = p*1
    grind
  | succ n ih =>
    rw [denom,product,ih,normal]
    grind

theorem step_inverse (p a : K) (hp : p ≠ 0) (ha : 1+a ≠ 0) :
    (p*(1+a))⁻¹ * (1+a) = p⁻¹ ∧
    1-(p*(1+a))⁻¹ * p = a/(1+a) := by
  have f : p*p⁻¹ = 1 := by grind
  have g : (1+a)*(1+a)⁻¹ = 1 := by grind
  have h : p*(1+a)*(p*(1+a))⁻¹ = 1 := by grind
  grind

theorem inverse_list (n : Nat) (z b t p : K) (hp : p ≠ 0)
    (nz : normal n z b t ≠ 0) :
    backward p (denom n z b t) = (p⁻¹, entries n (coords n z b t)) := by
  induction n generalizing z b p with
  | zero => rfl
  | succ n ih =>
    rw [normal] at nz
    have a : 1+(z+t*(b-z)) ≠ 0 := by intro e; rw [e] at nz; grind
    have c : normal n (z*z) (b*b) t ≠ 0 := by intro e; rw [e] at nz; grind
    have q : p*(1+(z+t*(b-z))) ≠ 0 := by grind
    obtain ⟨q1,q2⟩ := step_inverse p (z+t*(b-z)) hp a
    simp only [denom,backward,ih _ _ _ q c,coords,entries,q1,q2]

theorem one_inverse (n : Nat) (z b t : K) (nz : normal n z b t ≠ 0) :
    product 1 (denom n z b t) = normal n z b t ∧
    (backward 1 (denom n z b t)).2 = entries n (coords n z b t) := by
  have one : (1:K) ≠ 0 := by grind
  rw [product_denom,inverse_list n z b t _ one nz]
  grind

#print axioms product_denom
#print axioms step_inverse
#print axioms inverse_list
#print axioms one_inverse
end RankTwo.Rows
