import PowerFold

/-!
Compare the Gram-matrix implementation of a block of consecutive rounds
with PowerFold.packet. The number of suffix variables m is unrestricted.
No assumptions about commitment authentication or challenge generation
are used.
-/
namespace GramFold
open Setup Lean.Grind PowerFold PadRounds
variable {K : Type} [Field K]

abbrev Matrix (K : Type) (n : Nat) := Bits n → Bits n → K

/-- After selecting n prefix bits the same m suffix bits are shared by
    both factors. T depends only on the first matrix coordinate. -/
def gram (k m n : Nat) (u v : Lanes K k (m+n)) (z : Table K (m+n)) : Matrix K n :=
  fun i j =>
    total k (fun l => total m (fun s => u l (plus m n i s) * v l (plus m n j s))) -
    total m (fun s => z (plus m n i s))

def diag (n : Nat) (g : Matrix K n) := total n (fun i => g i i)

def raw (n : Nat) (g : Matrix K (n+1)) :=
  (total n (fun i => g (false,i) (false,i)),
   total n (fun i => g (false,i) (false,i) + g (true,i) (true,i) -
                     g (true,i) (false,i) - g (false,i) (true,i)))

def interp (r a b : K) := a + r*(b-a)

def shrink (n : Nat) (r : K) (g : Matrix K (n+1)) : Matrix K n :=
  fun i j => interp r (interp r (g (false,i) (false,j)) (g (false,i) (true,j)))
                      (interp r (g (true,i) (false,j)) (g (true,i) (true,j)))

theorem split (m n : Nat) (f : Table K (m+n)) :
    total (m+n) f = total n (fun i => total m (fun s => f (plus m n i s))) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    change (total (m+n) (fun x => f (false,x)) + total (m+n) (fun x => f (true,x))) = _
    rw [ih,ih]
    rfl

theorem diagonal (k m n : Nat) (u v : Lanes K k (m+n)) (z : Table K (m+n)) :
    diag n (gram k m n u v z) = value k (m+n) u v z := by
  unfold diag gram value dot
  rw [total_sub,total_swap k n]
  simp only [split m n]

theorem coefficients (k m n : Nat) (u v : Lanes K k (m+(n+1))) (z : Table K (m+(n+1))) :
    raw n (gram k m (n+1) u v z) = pair k (m+n) u v z := by
  unfold raw gram pair first second
  simp only [plus,split m n]
  apply Prod.ext
  · dsimp only
    rw [total_sub,total_swap k n]
  · dsimp only
    rw [total_swap n k]
    congr 1
    funext i
    have cancel (a b c d s t : K) :
        (a-s)+(b-t)-(c-t)-(d-s) = a+b-c-d := by grind
    rw [cancel]
    simp only [← total_add, ← total_sub]
    congr 1
    funext l
    congr 1
    funext s
    grind

theorem transition (k m n : Nat) (u v : Lanes K k (m+(n+1))) (z : Table K (m+(n+1))) (r : K) :
    shrink n r (gram k m (n+1) u v z) =
    gram k m n (down k (m+n) r u) (down k (m+n) r v) (fold (m+n) r z) := by
  funext i j
  unfold shrink gram down fold
  simp only [plus]
  have separate (a b c d s t : K) :
      interp r (interp r (a-s) (b-s)) (interp r (c-t) (d-t)) =
      interp r (interp r a b) (interp r c d) - ((1-r)*s+r*t) := by
    unfold interp
    grind
  rw [separate]
  congr 1
  · unfold interp
    simp only [← total_add, ← total_sub, ← total_scale]
    congr 1
    funext l
    congr 1
    funext s
    grind
  · rw [total_add,total_scale,total_scale]

#print axioms diagonal
#print axioms coefficients
#print axioms transition
end GramFold
