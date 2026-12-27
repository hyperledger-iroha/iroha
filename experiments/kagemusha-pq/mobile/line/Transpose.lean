import PowerRows

/-!
The inverse-transform hypothesis supplies the ascending coefficient
at each address. Two low bits choose the interleaved lane, the other
bits choose a coefficient within it. The claim never divides by an
equality weight and permits zero lane weights.
-/
namespace RankTwo.Transpose
open Setup Lean.Grind RankTwo.Rows
variable {K : Type u} [Field K]

def address (n : Nat) (l : Bits 2) (j : Bits n) : Bits (n+2) := (l.1,l.2.1,j)

def column (n : Nat) (coeff : Table K (n+2)) (l : Bits 2) : Table K n :=
  fun j => coeff (address n l j)

theorem layout (n : Nat) (l : Bits 2) (j : Bits n) :
    number (n+2) (address n l j) = number 2 l + 4 * number n j := by
  obtain ⟨a,b,rest⟩ := l
  simp only [address,number]
  omega

theorem stride (x : K) (j : Nat) : x ^ (4*j) = (x^4) ^ j := by
  induction j with
  | zero => simp only [Nat.mul_zero, Semiring.pow_zero]
  | succ j ih =>
    rw [Nat.mul_succ,Semiring.pow_add,ih,Semiring.pow_succ (x^4)]

/-- The forward loop starts with scale and p = u^4. -/
def accumulate : (n : Nat) → K → K → Vec K n → K
  | 0, _, v, _ => v
  | n+1, p, v, (r,rs) => accumulate n (p*p) (v*(1-r+r*p)) rs

theorem accumulated (n : Nat) (p v : K) (r : Vec K n) :
    accumulate n p v r = v * geometric n p r := by
  induction n generalizing p v with
  | zero => simp only [accumulate,geometric]; grind
  | succ n ih =>
    obtain ⟨a,t⟩ := r
    rw [accumulate,ih,geometric]; grind

def dual (n : Nat) (u : Table K (n+2)) (scale : K) (r : Vec K n) (l : Bits 2) :
    Table K (n+2) :=
  fun i => accumulate n ((u i)^4) scale r * (u i)^number 2 l

/-- Exactly the coefficient functional applied to one inverse-transform row. -/
theorem kernel (n : Nat) (u : Table K (n+2)) (scale : K) (r : Vec K n)
    (l : Bits 2) (i : Bits (n+2)) :
    dual n u scale r l i =
      mle n (fun j => scale * (u i) ^ number (n+2) (address n l j)) r := by
  have split : (fun j => scale * (u i) ^ number (n+2) (address n l j)) =
      (fun j => (scale * (u i)^number 2 l) * (((u i)^4)^number n j)) := by
    funext j
    rw [layout,Semiring.pow_add,stride]; grind
  rw [dual,accumulated,split,mle_scale,mle_power]; grind

theorem mul_total (n : Nat) (f : Table K n) (c : K) :
    total n (fun i => f i * c) = total n f * c := by
  have comm : (fun i => f i * c) = (fun i => c * f i) := by funext i; grind
  rw [comm,total_scale]; grind

theorem lane_match (n : Nat) (value u coeff : Table K (n+2)) (scale : K) (r : Vec K n)
    (inv : ∀ j : Bits (n+2),
      total (n+2) (fun i => value i * (scale * (u i) ^ number (n+2) j)) = coeff j)
    (l : Bits 2) :
    dot (n+2) value (dual n u scale r l) = mle n (column n coeff l) r := by
  let f := fun (i : Bits (n+2)) (j : Bits n) =>
    value i * (scale * (u i) ^ number (n+2) (address n l j)) * chi n r j
  have row (i : Bits (n+2)) : value i * dual n u scale r l i = total n (f i) := by
    rw [kernel,mle,dot,← total_scale]
    congr 1
    funext j
    unfold f
    grind
  have col (j : Bits n) : total (n+2) (fun i => f i j) = column n coeff l j * chi n r j := by
    unfold f column
    rw [mul_total,inv]
  unfold dot
  rw [funext row,total_swap n (n+2) f,funext col]
  rfl

theorem transpose (n : Nat) (value u coeff : Table K (n+2)) (scale : K) (r : Vec K n)
    (inv : ∀ j : Bits (n+2),
      total (n+2) (fun i => value i * (scale * (u i) ^ number (n+2) j)) = coeff j)
    (s : Table K 2) :
    total 2 (fun l => s l * dot (n+2) value (dual n u scale r l)) =
    total 2 (fun l => s l * mle n (column n coeff l) r) := by
  congr 1
  funext l
  rw [lane_match n value u coeff scale r inv]

def lanes (a b c : K) : Table K 2
  | (false,false,_) => 0
  | (true,false,_) => a
  | (false,true,_) => b
  | (true,true,_) => c

theorem wallet (value u coeff : Table K 17) (scale : K) (r : Vec K 15)
    (inv : ∀ j : Bits 17,
      total 17 (fun i => value i * (scale * (u i) ^ number 17 j)) = coeff j)
    (s₁ s₂ s₃ : K) :
    total 2 (fun l => lanes s₁ s₂ s₃ l * dot 17 value (dual 15 u scale r l)) =
    total 2 (fun l => lanes s₁ s₂ s₃ l * mle 15 (column 15 coeff l) r) :=
  transpose 15 value u coeff scale r inv (lanes s₁ s₂ s₃)

#print axioms layout
#print axioms stride
#print axioms accumulated
#print axioms kernel
#print axioms mul_total
#print axioms lane_match
#print axioms transpose
#print axioms wallet
end RankTwo.Transpose
