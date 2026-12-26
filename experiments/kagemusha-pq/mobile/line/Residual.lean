import Conj
import Silent

/-!
Adjust a projected residual vanishing at z and b to vanish also at both
conjugates, with exactly the same polynomial on the line. The correction
has at most seven coefficients. This proof works for arbitrary row
counts 2^(n+3) and hence the wallet's n = 12.
-/
namespace RankTwo.Coupled
open Lean.Grind Setup RankTwo.Rows
variable {K : Type u} [Field K]

theorem dot_add (n : Nat) (p q v : Table K n) (s : K) :
    dot n (fun i => p i + s*q i) v = dot n p v + s*dot n q v := by
  simp only [dot,← total_scale,← total_add]
  congr 1
  funext i
  grind

def atX (n : Nat) (x : K) (p : Table K n) := dot n p (powers n x)

theorem at_step (n : Nat) (x : K) (p : Table K (n+1)) :
    atX (n+1) x p = atX n (x*x) (face p false) + x*atX n (x*x) (face p true) := by
  have e := section_step n p x x 0
  rw [section_zero,section_zero,show x+0*(x-x)=x from by grind] at e
  exact e

theorem at_add (n : Nat) (p q : Table K n) (x s : K) :
    atX n x (fun i => p i + s*q i) = atX n x p + s*atX n x q :=
  dot_add n p q (powers n x) s

def factor (z b x : K) := (x-z)*(x-b)

theorem adjusted (n : Nat) (p : Table K (n+2)) (z b x : K) (u : Table K n) :
    atX (n+2) x (adjust n p z b u) =
      atX (n+2) x p + factor z b x * atX n (x*x*(x*x)) u := by
  have e0 : face (face (adjust n p z b u) false) false =
       (fun i => face (face p false) false i + z*b*u i) := rfl
  have e1 : face (face (adjust n p z b u) true) false =
       (fun i => face (face p true) false i + (-(z+b))*u i) := rfl
  have e2 : face (face (adjust n p z b u) false) true =
       (fun i => face (face p false) true i + 1*u i) := rfl
  have e3 : face (face (adjust n p z b u) true) true =
       face (face p true) true := rfl
  simp only [at_step,e0,e1,e2,e3,at_add,factor]
  grind

def constant : (n : Nat) → K → Table K n
  | 0, a, _ => a
  | n+1, a, (d,i) => constant n (if d then 0 else a) i

theorem at_constant (n : Nat) (a x : K) :
    atX n x (constant n a) = a := by
  induction n generalizing a x with
  | zero => simp only [atX,dot,total,constant,powers,number,Semiring.pow_zero]; grind
  | succ n ih =>
    rw [at_step,show face (constant (n+1) a) false = constant n a from rfl,
         show face (constant (n+1) a) true = constant n (0:K) from rfl,ih,ih]
    grind

def linear (n : Nat) (a d : K) : Table K (n+1)
  | (i,x) => constant n (if i then d else a) x

theorem at_linear (n : Nat) (a d x : K) :
    atX (n+1) x (linear n a d) = a + x*d := by
  rw [at_step,show face (linear n a d) false = constant n a from rfl,
      show face (linear n a d) true = constant n d from rfl,at_constant,at_constant]

def fourth (x : K) := x*x*(x*x)

theorem two_zero (x y u v X Y : K) (h : X ≠ 0) (g : Y ≠ 0)
    (ne : y-x ≠ 0) :
    ∃ a d : K, u+X*(a+x*d) = 0 ∧ v+Y*(a+y*d) = 0 := by
  let d := ((-v)/Y-(-u)/X)/(y-x)
  have h1 : (y-x)*(y-x)⁻¹ = 1 := by grind
  have h2 : X*X⁻¹ = 1 := by grind
  have h3 : Y*Y⁻¹ = 1 := by grind
  have d1 : (y-x)*d = (-v)/Y-(-u)/X := by unfold d; grind
  refine ⟨(-u)/X-x*d,d,?_,?_⟩
  · grind
  · have e : (-u)/X-x*d + y*d = (-v)/Y := by grind
    rw [e]
    grind

/-- A companion table with the same line tape and four prescribed zeros. -/
theorem correct (s : Conj K) (n : Nat) (p : Table K (n+3)) (z b : K)
    (hz : atX (n+3) z p = 0) (hb : atX (n+3) b p = 0)
    (nz : factor z b (s.app z) ≠ 0) (nb : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0) :
    ∃ q : Table K (n+3),
       atX (n+3) z q = 0 ∧ atX (n+3) (s.app z) q = 0 ∧
       atX (n+3) b q = 0 ∧ atX (n+3) (s.app b) q = 0 ∧
       ∀ k, c (n+3) k z b q = c (n+3) k z b p := by
  obtain ⟨a,d,h1,h2⟩ :=
    two_zero (fourth (s.app z)) (fourth (s.app b)) (atX (n+3) (s.app z) p)
      (atX (n+3) (s.app b) p) (factor z b (s.app z)) (factor z b (s.app b)) nz nb ne
  refine ⟨adjust (n+1) p z b (linear n a d),?_,?_,?_,?_,?_⟩
  · rw [adjusted,hz]; unfold factor; grind
  · rw [adjusted,at_linear]; exact h1
  · rw [adjusted,hb]; unfold factor; grind
  · rw [adjusted,at_linear]; exact h2
  · intro k; exact silent (n+1) k p z b (linear n a d)

#print axioms adjusted
#print axioms correct
end RankTwo.Coupled
