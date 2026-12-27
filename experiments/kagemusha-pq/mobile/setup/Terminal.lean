import Pair
/-!
Public recomputation and a pointwise quadratic consistency lemma.
The latter concerns three fixed distinct field elements, without any
claim about adaptive sampling or distributions of challenges.
-/
namespace Setup
open Lean.Grind
variable {K : Type u} [Field K]
variable {m n : Nat}

def collapse : (n : Nat) → Table K n → Vec K n → K
  | 0, f, _ => f PUnit.unit
  | n+1, f, (r,rs) => collapse n (fold n r f) rs

theorem collapse_mle (n : Nat) (f : Table K n) (u : Vec K n) :
    collapse n f u = mle n f u := by
  induction n with
  | zero =>
    change f PUnit.unit = f PUnit.unit * 1
    grind
  | succ n ih =>
    obtain ⟨r,rs⟩ := u
    rw [collapse, ih, fold_mle]

theorem mle_swap (m n : Nat) (f : Bits n → Table K m)
    (d : Vec K n) (j : Vec K m) :
    mle n (fun x => mle m (f x) j) d =
      mle m (fun y => mle n (fun x => f x y) d) j := by
  unfold mle dot
  have swap_one (k : Nat) (g : Table K k) (v : K) :
      total k g * v = total k (fun x => g x * v) := by
    have h : (fun x => g x * v) = (fun x => v * g x) := by funext x; grind
    rw [h, total_scale]
    grind
  simp only [swap_one]
  rw [total_swap]
  congr 1
  funext x
  congr 1
  funext y
  grind

/-- Two blocks of public polynomial columns, indexed by role and column.
    First contract each polynomial against the 15-coordinate row weight. -/
def direct (a : Panel K m n) (d : Vec K n) (j : Vec K m) (t : K) :=
  let row := fun b => mle m (fun k => mle n (a b k) d) j
  (1-t)*row false + t*row true

theorem recompute (a : Panel K m n) (d : Vec K n) (j : Vec K m) (t : K) :
    mle (1+m+n) (array a) (point d j t) = direct a d j t := by
  unfold array point direct
  rw [mle_block]
  simp only [mle_block]
  rw [mle_swap m n]
  have aux (k : Bits m) :
      mle n (fun x => mle 1 (fun b => a b.1 k x) (t,PUnit.unit)) d =
        mle 1 (fun b => mle n (a b.1 k) d) (t,PUnit.unit) := by
    exact mle_swap 1 n (fun x b => a b.1 k x) d (t,PUnit.unit)
  simp only [aux]
  rw [mle_swap 1 m]
  rw [mle_next 0]
  simp only [show ∀ f : Table K 0, mle 0 f PUnit.unit = f PUnit.unit from
    fun f => by change f PUnit.unit * 1 = f PUnit.unit; grind]

private theorem secant (s c q u v w x y : K) (ne : x ≠ y)
    (hx : update s c q x = update u v w x)
    (hy : update s c q y = update u v w y) :
    s-c-c-q+(x+y)*q = u-v-v-w+(x+y)*w := by
  unfold update at hx hy
  have h : (x-y)*((s-c-c-q+(x+y)*q)-(u-v-v-w+(x+y)*w)) = 0 := by grind
  grind

/-- A wrong incoming claim cannot match the correct round polynomial
    at three distinct coordinates. All round data here are fixed. -/
theorem three_points (s c q u v w x y z : K) (xy : x ≠ y) (xz : x ≠ z) (yz : y ≠ z)
    (hx : update s c q x = update u v w x)
    (hy : update s c q y = update u v w y)
    (hz : update s c q z = update u v w z) :
    s=u ∧ c=v ∧ q=w := by
  have one := secant s c q u v w x y xy hx hy
  have two := secant s c q u v w x z xz hx hz
  have h : (y-z)*(q-w)=0 := by grind
  have qe : q=w := by grind
  have h' : s-c-c = u-v-v := by grind
  unfold update at hx
  rw [h',qe] at hx
  have cv : c=v := by grind
  exact ⟨by grind, cv, qe⟩

/-- The affine implementation uses this ordering of subtraction and
    multiplication to update each entry. -/
theorem fold_entry (a b r : K) : a+r*(b-a)=(1-r)*a+r*b := by grind

/-- The private tape reduces both parent claims to a single value
    recomputed directly from public panels. -/
theorem public_decision (a : Panel K 6 15) (p q : Parent K 6 15)
    (d : Vec K 15) (j : Vec K 6) (t : K) :
    let a' := pad 47 a
    replay 22 (trueRhs 47 a' p + trueRhs 47 a' q)
      (messages 22 (array a') (pair 47 p q) (point d j t)) (point d j t) =
      direct a' d j t * (atParent 47 p d j t + atParent 47 q d j t) := by
  exact Eq.trans (monetary a p q d j t)
    (congrArg (fun h => h * (atParent 47 p d j t + atParent 47 q d j t))
      (recompute (pad 47 a) d j t))

#print axioms fold_entry
#print axioms public_decision
#print axioms collapse_mle
#print axioms mle_swap
#print axioms recompute
#print axioms three_points
end Setup
