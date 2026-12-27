import Tensor
import PadRounds
import RoundCount

/-!
A quadratic sumcheck over product lanes. Multiply each row's first factor
and output by its equality weight before folding. Repeatedly interpolate
these tables, rather than interpolating an extra outer weight. A retained
linear form on the same private tables is still required.
-/
namespace PowerFold
open Setup Lean.Grind PadRounds RankTwo.Transpose.DegreeCount
variable {K : Type} [Field K]

abbrev Lanes (K : Type) (k n : Nat) := Bits k → Table K n

def value (k n : Nat) (u v : Lanes K k n) (z : Table K n) :=
  total k (fun i => dot n (u i) (v i)) - total n z

def pair (k n : Nat) (u v : Lanes K k (n+1)) (z : Table K (n+1)) :=
  (total k (fun i => first n (u i) (v i)) - total n (fun x => z (false,x)),
   total k (fun i => second n (u i) (v i)))

def down (k n : Nat) (x : K) (u : Lanes K k (n+1)) : Lanes K k n :=
  fun i => fold n x (u i)

theorem together (k n : Nat) (u v : Lanes K k (n+1)) (z : Table K (n+1)) (x : K) :
    foldAt (value k (n+1) u v z) (pair k n u v z) x =
    value k n (down k n x u) (down k n x v) (fold n x z) := by
  have prod :
      foldAt (total k (fun i => dot (n+1) (u i) (v i)))
        (total k (fun i => first n (u i) (v i)),total k (fun i => second n (u i) (v i))) x =
      total k (fun i => dot n (fold n x (u i)) (fold n x (v i))) := by
    unfold foldAt
    dsimp only
    simp only [← total_scale, ← total_sub, ← total_add]
    congr 1
    funext i
    have h := honest n (u i) (v i) x
    unfold update at h
    grind
  have zz : total n (fold n x z) =
      (1-x)*total n (fun j => z (false,j)) + x*total n (fun j => z (true,j)) := by
    unfold fold
    rw [total_add,total_scale,total_scale]
  unfold value
  have head : total (n+1) z =
      total n (fun i => z (false,i)) + total n (fun i => z (true,i)) := rfl
  rw [zz,head]
  unfold pair down
  unfold foldAt at *
  dsimp only at *
  grind

def packet (k : Nat) : (n : Nat) → Lanes K k n → Lanes K k n → Table K n →
    Vec K n → Vec (K × K) n → K → Vec (K × K) n
  | 0, _, _, _, _, _, _ => ()
  | n+1, u, v, z, (r,rs), (p,ps), a =>
    (addPad (pair k n u v z) p (2^n) a,
     packet k n (down k n r u) (down k n r v) (fold n r z) rs ps (PadRounds.next a r p))

def carry : (n : Nat) → Vec K n → Vec (K × K) n → K → K
  | 0, _, _, a => a
  | n+1, (r,rs), (p,ps), a => carry n rs ps (PadRounds.next a r p)

def terminal (k n : Nat) (u v : Lanes K k n) (z : Table K n) (r : Vec K n) :=
  total k (fun i => mle n (u i) r * mle n (v i) r) - mle n z r

/-- The same pair mask as the projection transcript can be used, with
    fresh independent coefficients and a new domain separator. -/
theorem check (h : (2:K) ≠ 0) (k n : Nat) (u v : Lanes K k n) (z : Table K n)
    (r : Vec K n) (pads : Vec (K × K) n) (a : K) :
    replay n (value k n u v z + 2^n * a) (packet k n u v z r pads a) r =
    terminal k n u v z r + carry n r pads a := by
  induction n generalizing a with
  | zero =>
    simp only [value,terminal,replay,carry,mle,dot,total,chi,
        Semiring.pow_zero,Semiring.mul_one,Semiring.one_mul]
  | succ n ih =>
    obtain ⟨x,rs⟩ := r
    obtain ⟨p,ps⟩ := pads
    have step := foldStep h (pair k n u v z) p (2^n) a (value k (n+1) u v z) x
    rw [together] at step
    rw [packet,replay,carry]
    have atRow (s c q t : K) : update s c q t = foldAt s (c,q) t := by
      unfold update foldAt
      dsimp
      grind
    have power : (2:K)^(n+1) = 2 * 2^n := by rw [Semiring.pow_succ]; grind
    rw [atRow,power,step,ih]
    simp only [terminal,down,fold_mle]

def lin (x y r s u v z a b m : K) :=
  x * u + y * v - z + a * (r-x) + b * (s-y) + m

/-- At the two claimed first factors, the second factors, aggregate
    output and mask form a single linear query. -/
theorem pairQuery (n : Nat) (u v : Lanes K 1 n) (z : Table K n)
    (r : Vec K n) (a b m : K) :
    let x := mle n (u (false,())) r
    let y := mle n (u (true,())) r
    lin x y x y (mle n (v (false,())) r) (mle n (v (true,())) r) (mle n z r) a b m =
      terminal 1 n u v z r + m := by
  simp only [lin,terminal,total]
  grind

/-- Uniqueness for the batched terminal equation under exact agreement at
    independently variable challenges, with the entire prior view fixed. -/
theorem separate (x y u v z m r s w : K) (p q : K) (diff : p ≠ q)
    (a : lin x y r s u v z p p m = w)
    (b : lin x y r s u v z q p m = w)
    (c : lin x y r s u v z p q m = w) :
    r = x ∧ s = y ∧ w = r*u + s*v - z + m := by
  unfold lin at *
  have inv := Field.mul_inv_cancel (show p-q ≠ 0 by grind)
  grind

theorem rounds33 (d : Alphabet K) (p : RoundCount.Plan K 33) (z : K) (nz : z ≠ 0) :
    RoundCount.matchesAt d 33 p z * q d ≤ 66 * q d ^ 33 :=
  RoundCount.rounds d 33 p z nz

#print axioms together
#print axioms check
#print axioms pairQuery
#print axioms separate
#print axioms rounds33
end PowerFold
