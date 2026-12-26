import PadRounds
import Tensor

/-!
Completeness for the simultaneous three low lanes and one high-coefficient
probe. Each of 128 groups (56 zero-padded) folds the four probes in the
same order as the corresponding public weights. The residual is one
linear functional of the private table together with its lane-zero pads.
-/
namespace FourFold
open Setup Lean.Grind PadRounds
variable {K : Type} [Field K]

abbrev Probes (K : Type) (n : Nat) := Bits 7 → Table K n

def value (n : Nat) (w v : Probes K n) := total 7 (fun i => dot n (w i) (v i))

def pair (n : Nat) (w v : Probes K (n+1)) : K × K :=
  (total 7 (fun i => first n (w i) (v i)), total 7 (fun i => second n (w i) (v i)))

def down (n : Nat) (x : K) (w : Probes K (n+1)) : Probes K n :=
  fun i => fold n x (w i)

theorem together (n : Nat) (w v : Probes K (n+1)) (x : K) :
    foldAt (value (n+1) w v) (pair n w v) x = value n (down n x w) (down n x v) := by
  have each (i : Bits 7) := honest n (w i) (v i) x
  unfold foldAt value pair down
  simp only [← total_scale, ← total_sub, ← total_add]
  congr 1
  funext i
  have h := each i
  unfold update at h
  grind

def packet : (n : Nat) → Probes K n → Probes K n → Vec K n → Vec (K × K) n →
    K → Vec (K × K) n
  | 0, _, _, _, _, _ => ()
  | n+1, w, v, (r,rs), (p,ps), acc =>
    (addPad (pair n w v) p (2^n) acc,
     packet n (down n r w) (down n r v) rs ps (PadRounds.next acc r p))

def carry : (n : Nat) → Vec K n → Vec (K × K) n → K → K
  | 0, _, _, acc => acc
  | n+1, (r,rs), (p,ps), acc => carry n rs ps (PadRounds.next acc r p)

def terminal (n : Nat) (w v : Probes K n) (r : Vec K n) :=
  total 7 (fun i => mle n (w i) r * mle n (v i) r)

theorem check (h : (2:K) ≠ 0) (n : Nat) (w v : Probes K n) (r : Vec K n)
    (pads : Vec (K × K) n) (acc : K) :
    replay n (value n w v + 2^n * acc) (packet n w v r pads acc) r =
    terminal n w v r + carry n r pads acc := by
  induction n generalizing acc with
  | zero =>
    simp only [value,terminal,replay,carry,mle,dot,total,chi,
        Semiring.pow_zero,Semiring.mul_one,Semiring.one_mul]
  | succ n ih =>
    obtain ⟨x,rs⟩ := r
    obtain ⟨p,ps⟩ := pads
    have step := foldStep h (pair n w v) p (2^n) acc (value (n+1) w v) x
    rw [together] at step
    rw [packet,replay,carry]
    have atRow (s c q t : K) : update s c q t = foldAt s (c,q) t := by
      unfold update foldAt
      dsimp
      grind
    have power : (2:K)^(n+1) = 2 * 2^n := by rw [Semiring.pow_succ]; grind
    rw [atRow,power,step,ih]
    simp only [terminal,down,fold_mle]

/-- Exchange the projection and group sums in the terminal form. -/
theorem direct (n : Nat) (w v : Probes K n) (r : Vec K n) :
    terminal n w v r =
    total n (fun j => chi n r j * total 7 (fun i => v i j * mle n (w i) r)) := by
  let f := fun i j => mle n (w i) r * (v i j * chi n r j)
  have col (i : Bits 7) : mle n (w i) r * mle n (v i) r = total n (f i) := by
    unfold f
    rw [total_scale]
    rfl
  unfold terminal
  rw [funext col,total_swap n 7 f]
  congr 1
  funext j
  rw [← total_scale]
  congr 1
  funext i
  unfold f
  grind

/-- Two rounds over the four probes. Each weight is one scalar per
    group, multiplying the same projection of that group's leaf values. -/
theorem two (h : (2:K) ≠ 0) (w v : Probes K 2) (r : Vec K 2)
    (pads : Vec (K × K) 2) :
    replay 2 (value 2 w v) (packet 2 w v r pads 0) r =
    total 7 (fun i => mle 2 (w i) r * mle 2 (v i) r) +
    carry 2 r pads 0 := by
  have e := check h 2 w v r pads 0
  rw [Semiring.mul_zero,Semiring.add_zero] at e
  exact e

#print axioms together
#print axioms check
#print axioms direct
#print axioms two
end FourFold
