import Std

/-!
Two coefficients suffice for an honest product sumcheck round over a field.
This module models a multilinear extension by the Boolean equality kernel.
The full reduction theorem holds for every vector of verifier coordinates.
-/
namespace Setup
open Lean.Grind
variable {K : Type u} [Field K]

/-- A length-indexed vector with the next coordinate at the head. -/
def Vec (α : Type u) : Nat → Type u
  | 0 => PUnit
  | n+1 => α × Vec α n

abbrev Bits (n : Nat) := Vec Bool n
abbrev Table (K : Type u) (n : Nat) := Bits n → K

/-- Sum over exactly the n-dimensional Boolean cube. -/
def total : (n : Nat) → Table K n → K
  | 0, f => f PUnit.unit
  | n+1, f => total n (fun x => f (false,x)) + total n (fun x => f (true,x))

theorem total_add (n : Nat) (f g : Table K n) :
    total n (fun x => f x + g x) = total n f + total n g := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [total]
    rw [ih (fun x => f (false,x)) (fun x => g (false,x)),
        ih (fun x => f (true,x)) (fun x => g (true,x))]
    grind

theorem total_scale (n : Nat) (a : K) (f : Table K n) :
    total n (fun x => a * f x) = a * total n f := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [total]
    rw [ih (fun x => f (false,x)), ih (fun x => f (true,x))]
    grind

theorem total_sub (n : Nat) (f g : Table K n) :
    total n (fun x => f x - g x) = total n f - total n g := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [total]
    rw [ih (fun x => f (false,x)) (fun x => g (false,x)),
        ih (fun x => f (true,x)) (fun x => g (true,x))]
    grind

def dot (n : Nat) (f g : Table K n) := total n (fun x => f x * g x)

def chi : (n : Nat) → Vec K n → Table K n
  | 0, _, _ => 1
  | n+1, (r,rs), (b,x) => (if b then r else 1-r) * chi n rs x

def mle (n : Nat) (f : Table K n) (r : Vec K n) := dot n f (chi n r)

def fold (n : Nat) (r : K) (f : Table K (n+1)) : Table K n :=
  fun x => (1-r)*f (false,x) + r*f (true,x)

/-- The linear Boolean interpolation is compatible with the equality kernel. -/
theorem fold_mle (n : Nat) (t : K) (f : Table K (n+1)) (rs : Vec K n) :
    mle n (fold n t f) rs = mle (n+1) f (t,rs) := by
  simp only [mle, dot, fold, total, chi, Bool.false_eq_true, if_false, if_true]
  rw [← total_add]
  congr 1
  funext x
  grind

/-- Reconstruct the linear coefficient from the current claim at 0 and 1. -/
def update (s c q r : K) := c + r*(s-c-c-q+r*q)

theorem endpoints (s c q : K) : update s c q 0 + update s c q 1 = s := by
  unfold update
  grind

theorem reconstruct (c b q s : K) (h : c+(c+b+q)=s) (r : K) :
    update s c q r = c + r*(b+r*q) := by
  unfold update
  grind

def first (n : Nat) (f g : Table K (n+1)) :=
  total n (fun x => f (false,x) * g (false,x))

def second (n : Nat) (f g : Table K (n+1)) :=
  total n (fun x => (f (true,x)-f (false,x)) * (g (true,x)-g (false,x)))

theorem honest (n : Nat) (f g : Table K (n+1)) (r : K) :
    update (dot (n+1) f g) (first n f g) (second n f g) r =
    dot n (fold n r f) (fold n r g) := by
  simp only [update, dot, first, second, fold, total]
  simp only [← total_scale, ← total_sub, ← total_add]
  congr 1
  funext x
  grind

def messages : (n : Nat) → Table K n → Table K n → Vec K n → Vec (K × K) n
  | 0, _, _, _ => PUnit.unit
  | n+1, f, g, (r,rs) =>
    ((first n f g, second n f g), messages n (fold n r f) (fold n r g) rs)

def replay : (n : Nat) → K → Vec (K × K) n → Vec K n → K
  | 0, s, _, _ => s
  | n+1, s, ((c,q),tail), (r,rs) => replay n (update s c q r) tail rs

/-- Exact completeness of all n rounds including n = 22. -/
theorem endpoint (n : Nat) (f g : Table K n) (rs : Vec K n) :
    replay n (dot n f g) (messages n f g rs) rs = mle n f rs * mle n g rs := by
  induction n with
  | zero => simp only [replay, mle, dot, total, chi]; grind
  | succ n ih =>
    obtain ⟨r,rs⟩ := rs
    rw [messages, replay, honest, ih, fold_mle, fold_mle]

#print axioms endpoints
#print axioms reconstruct
#print axioms honest
#print axioms fold_mle
#print axioms endpoint
end Setup
