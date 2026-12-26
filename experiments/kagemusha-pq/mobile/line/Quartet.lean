import Orthogonal

/-!
Bridge from the four consecutive full-oracle entries to the Horner
sample in the last lane-zero polynomial. For a full table the identity
holds for its recovered coefficient list regardless of the degree test.
-/
namespace RankTwo.Transpose.Quartet
open Setup Lean.Grind
variable {K : Type u} [Field K]

def eval (n : Nat) (a : Table K (n+2)) (x : K) : K :=
  total (n+2) (fun j => a j * x ^ number (n+2) j)

def lane (n : Nat) (a : Table K (n+2)) (l : Bits 2) (x : K) : K :=
  total n (fun j => a (address n l j) * x ^ number n j)

private theorem one (n : Nat) (a : Table K (n+2)) (l : Bits 2) (x : K) :
    total n (fun j => a (address n l j) * x ^ number (n+2) (address n l j)) =
      x^number 2 l * lane n a l (x^4) := by
  unfold lane
  rw [← total_scale]
  congr 1
  funext j
  rw [layout,Semiring.pow_add,stride]
  grind

theorem split (n : Nat) (a : Table K (n+2)) (x : K) :
    eval n a x =
      lane n a (false,false,()) (x^4) + x * lane n a (true,false,()) (x^4)
      + x^2 * lane n a (false,true,()) (x^4) + x^3 * lane n a (true,true,()) (x^4) := by
  let f := fun l j => a (address n l j) * x ^ number (n+2) (address n l j)
  have h : eval n a x = total 2 (fun l => total n (f l)) := by
    rw [← total_block n 2 f]
    rfl
  have e (l : Bits 2) : total n (f l) = x^number 2 l * lane n a l (x^4) :=
    one n a l x
  rw [h,funext e]
  simp only [total,number,Bool.false_eq_true,if_true,if_false,Nat.zero_add,Nat.mul_zero,
    Nat.mul_one,Nat.reduceAdd,Semiring.pow_one,Semiring.pow_zero]
  grind

theorem cancel (n : Nat) (a : Table K (n+2)) (x w : K) (hw : w*w = -1) :
    eval n a x + eval n a (w*x) + eval n a (-x) + eval n a (-(w*x)) =
      4 * lane n a (false,false,()) (x^4) := by
  have h1 : (-x)^4 = x^4 := by grind
  have h2 : (w*x)^4 = x^4 := by grind
  have h3 : (-(w*x))^4 = x^4 := by grind
  simp only [split,h1,h2,h3]
  grind

def sum (n : Nat) (y : Table K (n+2)) (i : Bits n) : K :=
  y (false,false,i) + y (false,true,i) + y (true,false,i) + y (true,true,i)

theorem sample (n : Nat) (c : Coset K (n+2)) (half : c.step^(2^(n+1)) = -1)
    (a : Table K (n+2)) (i : Bits n) :
    sum n (evaluations c a) i = 4 * lane n a (false,false,())
      ((roots (n+2) c.start c.step (false,false,i))^4) := by
  let x := roots (n+2) c.start c.step (false,false,i)
  let w := c.step^(2^n)
  have hw : w*w = -1 := by
    unfold w
    rw [← Semiring.pow_add,← Nat.mul_two,← Nat.pow_succ,half]
  have b : roots (n+2) c.start c.step (false,true,i) = w * x := by
    simp only [x,w,roots,reversed,Bool.false_eq_true, if_false,if_true,Nat.zero_add,Semiring.pow_add]
    grind
  have d : roots (n+2) c.start c.step (true,false,i) = -x := by
    simp only [x,roots,reversed,Bool.false_eq_true, if_false,if_true,Nat.zero_add,Semiring.pow_add]
    grind
  have e : roots (n+2) c.start c.step (true,true,i) = -(w*x) := by
    simp only [x,w,roots,reversed,Bool.false_eq_true, if_false,if_true,Nat.zero_add,Semiring.pow_add]
    grind
  unfold sum evaluations
  rw [b,d,e]
  exact cancel n a x w hw

theorem oracle (c : Coset K 23) (half : c.step^(2^22) = -1) (inv : K)
    (norm : inv * 4 = 1) (y : Table K 23) (i : Bits 21) :
    inv * sum 21 y i =
    lane 21 (recover c y) (false,false,()) ((roots 23 c.start c.step (false,false,i))^4) := by
  have h := sample 21 c half (recover c y) i
  rw [reencode] at h
  rw [h, ← Semiring.mul_assoc,norm,Semiring.one_mul]

#print axioms split
#print axioms cancel
#print axioms sample
#print axioms oracle
end RankTwo.Transpose.Quartet
