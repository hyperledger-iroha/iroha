import Cube
/-!
Boolean table products and efficient evaluation after the reduction.
Index zero is the least significant index in each group.
-/
namespace Setup
open Lean.Grind
variable {K : Type u} [Field K]

/-- Concatenate the low variables followed by high ones. -/
def plus {α : Type u} (m : Nat) : (n : Nat) → Vec α n → Vec α m → Vec α (m+n)
  | 0, _, ys => ys
  | n+1, (x,xs), ys => (x,plus m n xs ys)

/-- Regard a table indexed by low and high bits as a single table. -/
def block (m : Nat) : (n : Nat) → (Bits n → Table K m) → Table K (m+n)
  | 0, f => f PUnit.unit
  | n+1, f => fun (x,xs) => block m n (fun ys => f (x,ys)) xs

theorem block_mul (m n : Nat) (f g : Bits n → Table K m) :
    (fun w => block m n f w * block m n g w) =
    block m n (fun x y => f x y * g x y) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext ⟨x,xs⟩
    exact congrFun (ih (fun ys => f (x,ys)) (fun ys => g (x,ys))) xs

omit [Field K] in
private theorem join_eq (op : K → K → K) {a b c d : K} (h : a=b) (j : c=d) :
    op a c = op b d := by rw [h,j]

theorem total_block (m n : Nat) (f : Bits n → Table K m) :
    total (m+n) (block m n f) = total n (fun x => total m (f x)) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    exact join_eq (· + ·) (ih (fun ys => f (false,ys))) (ih (fun ys => f (true,ys)))

theorem total_swap (m n : Nat) (f : Bits n → Table K m) :
    total n (fun x => total m (f x)) = total m (fun y => total n (fun x => f x y)) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [total]
    rw [ih (fun ys => f (false,ys)), ih (fun ys => f (true,ys)), ← total_add]

theorem block_dot (m n : Nat) (f g : Bits n → Table K m) :
    dot (m+n) (block m n f) (block m n g) = total n (fun x => dot m (f x) (g x)) := by
  unfold dot
  rw [block_mul, total_block]

theorem dot_add (n : Nat) (a f g : Table K n) :
    dot n a (fun x => f x + g x) = dot n a f + dot n a g := by
  unfold dot
  rw [← total_add]
  congr 1
  funext x
  grind

theorem dot_scale (n : Nat) (a f : Table K n) (c : K) :
    dot n a (fun x => c * f x) = c * dot n a f := by
  unfold dot
  rw [← total_scale]
  congr 1
  funext x
  grind

theorem mle_add (n : Nat) (f g : Table K n) (r : Vec K n) :
    mle n (fun x => f x + g x) r = mle n f r + mle n g r := by
  unfold mle dot
  rw [← total_add]
  congr 1
  funext x
  grind

theorem mle_scale (n : Nat) (f : Table K n) (c : K) (r : Vec K n) :
    mle n (fun x => c * f x) r = c * mle n f r := by
  unfold mle dot
  rw [← total_scale]
  congr 1
  funext x
  grind

/-- An MLE with its first coordinate separated out. -/
theorem mle_next (n : Nat) (f : Table K (n+1)) (r : K) (rs : Vec K n) :
    mle (n+1) f (r,rs) =
    (1-r)*mle n (fun x => f (false,x)) rs + r*mle n (fun x => f (true,x)) rs := by
  rw [← fold_mle]
  unfold fold
  rw [mle_add, mle_scale, mle_scale]

theorem mle_block (m n : Nat) (f : Bits n → Table K m) (lo : Vec K n) (hi : Vec K m) :
    mle (m+n) (block m n f) (plus m n lo hi) =
    mle n (fun x => mle m (f x) hi) lo := by
  induction n with
  | zero =>
    change mle m (f PUnit.unit) hi = mle m (f PUnit.unit) hi * 1
    grind
  | succ n ih =>
    obtain ⟨x,xs⟩ := lo
    rw [plus]
    change mle ((m+n)+1) (block m (n+1) f) (x,plus m n xs hi) = _
    rw [mle_next (m+n), mle_next n]
    exact join_eq (fun a b => (1-x)*a+x*b)
      (ih (fun ys => f (false,ys)) xs) (ih (fun ys => f (true,ys)) xs)

def eqBit (a r : K) : K := 1-(a+r)+(a*r+a*r)

/-- Fast equality polynomial evaluation at two extension points. -/
def eqPoint : (n : Nat) → Vec K n → Vec K n → K
  | 0, _, _ => 1
  | n+1, (x,xs), (r,rs) => eqBit x r * eqPoint n xs rs

theorem mle_chi (n : Nat) (u r : Vec K n) :
    mle n (chi n u) r = eqPoint n u r := by
  induction n with
  | zero =>
    change (1:K)*1=1
    grind
  | succ n ih =>
    obtain ⟨x,xs⟩ := u
    obtain ⟨y,ys⟩ := r
    rw [mle_next, eqPoint]
    simp only [chi, Bool.false_eq_true, if_false, if_true]
    rw [mle_scale, mle_scale, ih]
    unfold eqBit
    grind

def number : (n : Nat) → Bits n → Nat
  | 0, _ => 0
  | n+1, (b,xs) => (if b then 1 else 0) + 2 * number n xs

/-- Multilinear extension of powers in a low-bit-first table. -/
def geometric : (n : Nat) → K → Vec K n → K
  | 0, _, _ => 1
  | n+1, z, (r,rs) => (1+r*(z-1)) * geometric n (z*z) rs

private theorem power_double (z : K) (i : Nat) :
    z ^ (2*i) = (z*z) ^ i := by
  induction i with
  | zero => simp only [Nat.mul_zero, Semiring.pow_zero]
  | succ i ih =>
    rw [Nat.mul_succ, Semiring.pow_add, ih, Semiring.pow_succ (z*z)]
    grind

theorem mle_power (n : Nat) (z : K) (r : Vec K n) :
    mle n (fun d => z ^ number n d) r = geometric n z r := by
  induction n generalizing z with
  | zero =>
    change z^0*1=1
    grind
  | succ n ih =>
    obtain ⟨t,ts⟩ := r
    rw [mle_next, geometric]
    simp only [number, Bool.false_eq_true, if_false, if_true, Nat.zero_add]
    have high : (fun d => z ^ (1 + 2*number n d)) =
        (fun d => z * ((z*z)^number n d)) := by
      funext d
      rw [Semiring.pow_add, power_double]
      grind
    rw [high, mle_scale, ih]
    simp only [power_double, ih]
    grind

#print axioms total_block
#print axioms total_swap
#print axioms block_dot
#print axioms mle_block
#print axioms mle_chi
#print axioms mle_power
end Setup
