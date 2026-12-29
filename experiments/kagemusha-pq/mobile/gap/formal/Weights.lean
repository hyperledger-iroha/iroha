import Gap

/-!
Specialize the reversed public weights to the little-endian Boolean cube.
A coordinate added at position k selects the upper half with weight rₖ.
-/
namespace Gap
open Lean.Grind
variable {E : Type} [Field E]

def total (f : Nat → E) : Nat → E
  | 0 => 0
  | k+1 => f k + total f k

theorem total_split (f : Nat → E) (m n : Nat) :
    total f (m+n) = total f m + total (fun i => f (m+i)) n := by
  induction n with
  | zero => rw [Nat.add_zero,total]; grind
  | succ n ih => rw [Nat.add_succ,total,ih,total]; grind

theorem total_congr {f g : Nat → E} (n : Nat) (h : ∀ i, i < n → f i = g i) :
    total f n = total g n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [total,total,h n (by omega),ih (fun i hi => h i (by omega))]

theorem total_scaled (a : E) (f : Nat → E) (n : Nat) :
    total (fun i => a*f i) n = a*total f n := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total,ih]; grind

theorem reverse_eval (w : Nat → E) (z : E) (n k : Nat) :
    ev (reversePrefix w n k) z = total (fun i => w i * z^(n-1-i)) k := by
  induction k with
  | zero => rfl
  | succ k ih => rw [reversePrefix,ev,total,ih]

theorem dot_total (x w : Nat → E) (n : Nat) :
    dot x w n = total (fun i => x i * w i) n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [dot,total,ih]

def extend (w : Nat → E) (n : Nat) (r : E) (i : Nat) :=
  if i < n then (1-r) * w i else r * w (i-n)

theorem extend_reverse (w : Nat → E) (z r : E) (n : Nat) :
    ev (weights (extend w n r) (n+n)) z =
      (r+(1-r)*z^n) * ev (weights w n) z := by
  unfold weights
  rw [reverse_eval,reverse_eval,total_split]
  let f := fun i => w i * z^(n-1-i)
  have h1 : total (fun i => extend w n r i * z^(n+n-1-i)) n =
      total (fun i => ((1-r)*z^n)*f i) n := by
    apply total_congr
    intro i hi
    dsimp [extend,f]
    rw [if_pos hi,show n+n-1-i=n+(n-1-i) by omega,Semiring.pow_add]
    grind
  have h2 : total (fun i => extend w n r (n+i) * z^(n+n-1-(n+i))) n =
      total (fun i => r*f i) n := by
    apply total_congr
    intro i hi
    dsimp [extend,f]
    rw [if_neg (by omega),show n+i-n=i by omega,show n+n-1-(n+i)=n-1-i by omega]
    grind
  rw [h1,h2,total_scaled,total_scaled]
  unfold f
  grind

theorem extend_dot (x w : Nat → E) (r : E) (n : Nat) :
    dot x (extend w n r) (n+n) =
      (1-r) * dot x w n + r * dot (fun i => x (n+i)) w n := by
  rw [dot_total,dot_total,dot_total,total_split,←total_scaled,←total_scaled]
  congr 1
  · apply total_congr
    intro i hi
    dsimp [extend]
    rw [if_pos hi]
    grind
  · apply total_congr
    intro i _
    dsimp [extend]
    rw [if_neg (by omega),show n+i-n=i by omega]
    grind

def chi (r : Nat → E) : Nat → Nat → E
  | 0 => fun _ => 1
  | k+1 => extend (chi r k) (2^k) (r k)

def sparse (r : Nat → E) (z : E) : Nat → E
  | 0 => 1
  | k+1 => (r k + (1-r k)*z^(2^k:Nat)) * sparse r z k

def mle (r : Nat → E) : Nat → (Nat → E) → E
  | 0, x => x 0
  | k+1, x => (1-r k) * mle r k x + r k * mle r k (fun i => x (2^k+i))

theorem sparse_eq (r : Nat → E) (z : E) (k : Nat) :
    ev (weights (chi r k) (2^k)) z = sparse r z k := by
  induction k with
  | zero =>
    change 1 * z^(0:Nat) + 0 = 1
    rw [Semiring.pow_zero]
    grind
  | succ k ih => rw [chi,Nat.pow_succ,Nat.mul_two,extend_reverse,ih,sparse]

theorem mle_eq (r x : Nat → E) (k : Nat) :
    dot x (chi r k) (2^k) = mle r k x := by
  induction k generalizing x with
  | zero =>
    change x 0 * 1 + 0 = x 0
    grind
  | succ k ih => rw [chi,Nat.pow_succ,Nat.mul_two,extend_dot,ih,ih,mle]

theorem extract_mle (p x q r : Nat → E) (k : Nat) :
    coeff (product (padded p x q (2^k)) (weights (chi r k) (2^k))) (2^k+3) =
      mle r k x := by
  rw [extracted,mle_eq]

end Gap
