import Stack

/-!
Exact low-bit-first evaluation of the multilinear extension of the
geometric weights on an interval. No inverse is used. The coordinates
and t may be arbitrary field elements. The identities evaluate linear
functionals and make no claim about commitment or sampling behavior.
-/

namespace Gap.Interval
open Lean.Grind
variable {K : Type} [Field K]

def a (b : Nat → K) (i : Nat) := 1 - b i
def d (b : Nat → K) (t : K) (i : Nat) := b i * t^(2^i : Nat)
def P (b : Nat → K) (t : K) (i : Nat) := Stack.factors b t i
def C (b : Nat → K) (t : K) (i : Nat) := a b i * P b t i

theorem product (b : Nat → K) (t : K) (i : Nat) :
    P b t 0 = 1 ∧ P b t (i+1) = P b t i * (a b i + d b t i) := by
  refine ⟨rfl,?_⟩
  unfold P a d
  rw [Stack.factors]
  grind

/-- After i bits only the low i bits of m have been read. -/
def scan (b : Nat → K) (t : K) (m : Nat) : Nat → K
  | 0 => 0
  | i+1 =>
    let x := scan b t m i
    if m.testBit i then d b t i * x + C b t i else a b i * x

/-- Saturate at the right endpoint, including the full table m = 2^n. -/
def endpoint (b : Nat → K) (t : K) (n m : Nat) :=
  if m < 2^n then scan b t m n else P b t n

def cut (t : K) (m j : Nat) := if j < m then t^j else 0

def band (t : K) (lo hi j : Nat) :=
  if lo ≤ j ∧ j < hi then t^j else 0

private theorem congr_mle (b : Nat → K) (n : Nat) (f g : Nat → K)
    (eq : ∀ j, j < 2^n → f j = g j) : mle b n f = mle b n g := by
  rw [←mle_eq,←mle_eq,dot_total,dot_total]
  apply total_congr
  intro j hj
  rw [eq j hj]

private theorem scale (b : Nat → K) (n : Nat) (x : Nat → K) (k : K) :
    mle b n (fun j => k*x j) = k*mle b n x := by
  rw [←mle_eq,←mle_eq,dot_total,dot_total,←total_scaled]
  apply total_congr
  intro j _
  grind

private theorem zero (b : Nat → K) (n : Nat) :
    mle b n (fun _ => 0) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [mle,ih]; grind

private theorem combine (b : Nat → K) (n : Nat) (f g : Nat → K) (k : K) :
    mle b n (fun j => f j + k*g j) = mle b n f + k*mle b n g := by
  induction n generalizing f g with
  | zero => rfl
  | succ n ih =>
    simp only [mle]
    rw [ih,ih (fun j => f (2^n+j)) (fun j => g (2^n+j))]
    grind

private theorem bit_split (m i : Nat) :
    m % 2^(i+1) = if m.testBit i then 2^i + m % 2^i else m % 2^i := by
  rw [Nat.pow_succ,Nat.testBit_eq_decide_div_mod_eq]
  have h := Nat.mod_add_div (m % (2^i * 2)) (2^i)
  rw [Nat.mod_mod_of_dvd m (Nat.dvd_mul_right _ _),Nat.mod_mul_right_div_self] at h
  have bound := Nat.mod_lt (m / 2^i) (by decide : 0 < 2)
  by_cases e : m / 2^i % 2 = 1
  · rw [e,Nat.mul_one] at h
    simp only [e,decide_true,if_true]
    omega
  · have e' : m / 2^i % 2 = 0 := by omega
    rw [e',Nat.mul_zero,Nat.add_zero] at h
    simp [e,h]

private theorem full (b : Nat → K) (t : K) (i m : Nat) (h : 2^i ≤ m) :
    mle b i (cut t m) = P b t i := by
  unfold P
  rw [← Stack.geometric]
  apply congr_mle
  intro j hj
  rw [cut,if_pos (by omega)]

theorem prefix_scan (b : Nat → K) (t : K) (m n : Nat) :
    mle b n (cut t (m % 2^n)) = scan b t m n := by
  induction n with
  | zero => rw [mle,scan,cut,Nat.pow_zero,Nat.mod_one,if_neg (by omega)]
  | succ i ih =>
    -- The high half is empty below the midpoint, and otherwise repeats
    -- the previous prefix multiplied by the bit's geometric factor.
    rw [bit_split,mle,scan]
    split
    · have lo := full b t i (2^i + m % 2^i) (by omega)
      have hi : (fun j : Nat => cut t (2^i + m % 2^i) (2^i+j)) =
          (fun j : Nat => t^(2^i : Nat) * cut t (m % 2^i) j) := by
        funext j
        simp only [cut,Nat.add_lt_add_iff_left,Semiring.pow_add]
        split <;> grind
      rw [lo,hi,scale,ih]
      unfold C d a
      grind
    · have bound := Nat.mod_lt m (Nat.pow_pos (n := i) (by decide : 0 < 2))
      have hi : (fun j : Nat => cut t (m % 2^i) (2^i+j)) = (fun _ : Nat => (0:K)) := by
        funext j
        rw [cut,if_neg (by omega)]
      rw [hi,zero,ih]
      unfold a
      grind

/-- Correct for all endpoints, including zero, full width and beyond. -/
theorem prefix_mle (b : Nat → K) (t : K) (n m : Nat) :
    mle b n (cut t m) = endpoint b t n m := by
  unfold endpoint
  split
  · rename_i h
    simpa only [Nat.mod_eq_of_lt h] using prefix_scan b t m n
  · exact full b t n m (by omega)

theorem interval_mle (b : Nat → K) (t : K) (n lo hi : Nat) (h : lo ≤ hi) :
    mle b n (band t lo hi) = endpoint b t n hi - endpoint b t n lo := by
  have eq : band t lo hi = fun j => cut t hi j + (-1)*cut t lo j := by
    funext j
    simp only [band,cut]
    split <;> split <;> split <;> grind
  rw [eq,combine,prefix_mle,prefix_mle]
  grind

/-- Half-open forbidden intervals. Here first is the first unused
physical coordinate after the occupied classes in the current geometry.
Its value and the scatter map are supplied by the caller. -/
def forbidden (first : Nat) : List (Nat × Nat) :=
  [(first,524288), (524290,786432), (786434,983434), (983780,1048448),
   (1048477,1048480), (1048488,1048512), (1048530,1048560)]

def series (t : K) : List (Nat × Nat) → Nat → K
  | [] => fun _ => 0
  | (lo,hi)::rest => fun j => band t lo hi j + series t rest j

def ranges (b : Nat → K) (t : K) (n : Nat) : List (Nat × Nat) → K
  | [] => 0
  | (lo,hi)::rest =>
    (if lo ≤ hi then endpoint b t n hi - endpoint b t n lo else 0) + ranges b t n rest

private theorem plus (b : Nat → K) (n : Nat) (f g : Nat → K) :
    mle b n (fun j => f j + g j) = mle b n f + mle b n g := by
  have one (u : K) : 1*u = u := by grind
  simpa only [one] using combine b n f g 1

/-- Evaluate the sum even for an empty range list. Overlaps would
count with multiplicity, so a geometric layout must specify disjoint ranges. -/
theorem ranges_mle (b : Nat → K) (t : K) (n : Nat) (xs : List (Nat × Nat)) :
    mle b n (series t xs) = ranges b t n xs := by
  induction xs with
  | nil => exact zero b n
  | cons x xs ih =>
    obtain ⟨lo,hi⟩ := x
    rw [series,plus,ih,ranges]
    split
    · rename_i h
      rw [interval_mle b t n lo hi h]
    · have empty : band t lo hi = fun _ => 0 := by
        funext j
        rw [band,if_neg (by omega)]
      rw [empty,zero]

def atom (j : Nat) (w : K) (i : Nat) := if i = j then w else 0

private theorem atom_dot (x : Nat → K) (w : K) (j n : Nat) :
    dot x (atom j w) n = if j < n then x j * w else 0 := by
  induction n with
  | zero => simp [dot]
  | succ n ih =>
    rw [dot,ih,atom]
    split <;> split <;> split <;> grind

private theorem atom_mle (b : Nat → K) (w : K) (n j : Nat) (hj : j < 2^n) :
    mle b n (atom j w) = w * chi b n j := by
  have e : dot (atom j w) (chi b n) (2^n) = dot (chi b n) (atom j w) (2^n) := by
    rw [dot_total,dot_total]
    apply total_congr
    intro i _
    grind
  rw [← mle_eq,e,atom_dot,if_pos hj]
  grind

private theorem dot_zero (x : Nat → K) (n : Nat) :
    dot x (fun _ => 0) n = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [dot,ih]; grind

private theorem dot_combine (x f g : Nat → K) (k : K) (n : Nat) :
    dot x (fun j => f j + k*g j) n = dot x f n + k*dot x g n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

/-- In the four consecutive blocks [Y,0,U,V], address k in Y holds
the constant coefficient of the low pad. The last high coefficient
has exponent 2^n and the low endpoint difference has exponent 2^n+1. -/
def layout (t : K) (n k : Nat) (xs : List (Nat × Nat)) :=
  Stack.four n
    (fun j => series t xs j + (-t^(2^n+1 : Nat))*atom k 1 j)
    (fun _ => 0)
    (atom 0 (t^(2^n+1 : Nat)))
    (atom (2^n-1) (t^(2^n : Nat)))

def evaluate (b : Nat → K) (t : K) (n k : Nat) (xs : List (Nat × Nat)) :=
  (1-b (n+1))*(1-b n)*(ranges b t n xs - t^(2^n+1 : Nat)*chi b n k) +
  b (n+1)*((1-b n)*t^(2^n+1 : Nat)*chi b n 0 +
            b n*t^(2^n : Nat)*chi b n (2^n-1))

theorem layout_mle (b : Nat → K) (t : K) (n k : Nat) (xs : List (Nat × Nat))
    (hk : k < 2^n) :
    mle b (n+2) (layout t n k xs) = evaluate b t n k xs := by
  have hn : 0 < 2^n := Nat.pow_pos (by decide)
  rw [layout,Stack.four_mle,combine,ranges_mle,zero,atom_mle _ _ _ _ hk,
    atom_mle _ _ _ _ hn,atom_mle _ _ _ _ (by omega)]
  unfold evaluate
  grind

theorem layout_dot (y u v : Nat → K) (t : K) (n k : Nat) (xs : List (Nat × Nat))
    (hk : k < 2^n) :
    dot (Stack.four n y (fun _ => 0) u v) (layout t n k xs) (2^(n+2)) =
    dot y (series t xs) (2^n) + t^(2^n : Nat)*v (2^n-1) +
      t^(2^n+1 : Nat)*(u 0-y k) := by
  have hn : 0 < 2^n := Nat.pow_pos (by decide)
  rw [layout,Stack.four_dot,dot_combine,dot_zero,atom_dot,atom_dot,atom_dot,
    if_pos hk,if_pos hn,if_pos (by omega)]
  grind

/-- The same correction can be added to an arbitrary existing public
weight and evaluated using only the interval scans and three basis values. -/
theorem combined_mle (b w : Nat → K) (η t : K) (first : Nat) :
    mle b 22 (fun j => w j + η * layout t 20 (Panel.base+32) (forbidden first) j) =
    mle b 22 w + η * evaluate b t 20 (Panel.base+32) (forbidden first) := by
  have h := layout_mle b t 20 (Panel.base+32) (forbidden first) (by decide)
  rw [combine,h]

theorem combined_dot (y u v w : Nat → K) (η t : K) (first : Nat) :
    let x := Stack.four 20 y (fun _ => 0) u v
    dot x (fun j => w j + η * layout t 20 (Panel.base+32) (forbidden first) j) (2^22) =
      dot x w (2^22) +
      η * (dot y (series t (forbidden first)) (2^20) +
        t^(2^20 : Nat)*v (2^20-1) + t^(2^20+1 : Nat)*(u 0-y (Panel.base+32))) := by
  have h := layout_dot y u v t 20 (Panel.base+32) (forbidden first) (by decide)
  exact (dot_combine _ _ _ _ _).trans (congrArg (fun c => dot (Stack.four 20 y
    (fun _ => 0) u v) w (2^22) + η*c) h)

/-- A circuit can wire each bit of the changing endpoint to a constant
without changing its gate pattern. -/
theorem wired (b : Nat → K) (t : K) (m i : Nat) :
    let bit : K := if m.testBit i then 1 else 0
    scan b t m (i+1) =
      scan b t m i * (a b i + (d b t i - a b i)*bit) + C b t i * bit := by
  rw [scan]
  split <;> grind

theorem skip_low (b : Nat → K) (t : K) (m i : Nat) (h : m % 2^i = 0) :
    scan b t m i = 0 := by
  rw [← prefix_scan,h]
  have e : cut t 0 = fun _ => 0 := by funext j; rw [cut,if_neg (by omega)]
  rw [e,zero]

/-- The reader consumes the same prefix bits in descending order.
A right branch adds the entire skipped left subtree to the path sum. -/
def descend (b : Nat → K) (t : K) (m : Nat) : Nat → K → K
  | 0, _ => 0
  | i+1, path =>
    if m.testBit i then path*C b t i + descend b t m i (path*d b t i)
    else descend b t m i (path*a b i)

theorem reader (b : Nat → K) (t : K) (m n : Nat) (path : K) :
    descend b t m n path = path * scan b t m n := by
  induction n generalizing path with
  | zero => rw [descend,scan]; grind
  | succ n ih =>
    rw [descend,scan]
    split <;> rw [ih] <;> grind

/-- Allowed runs following the moving occupied prefix. -/
def runs : List (Nat × Nat) :=
  [(524288,524290), (786432,786434), (983434,983780), (1048448,1048477),
   (1048480,1048488), (1048512,1048530), (1048560,1048576)]

theorem complement (b : Nat → K) (t : K) (first : Nat) (h : first ≤ 524288) :
    ranges b t 20 (forbidden first) =
      P b t 20 - endpoint b t 20 first - ranges b t 20 runs := by
  have full : endpoint b t 20 1048576 = P b t 20 := by
    rw [endpoint,if_neg (by decide)]
  simp only [runs,forbidden,ranges,if_pos h,full]
  grind

/-- The same physical support predicate as the union of the prefix
and seven allowed runs, complemented within the table. -/
def exclude (first j : Nat) : Bool :=
  decide (¬ (j < first ∨ 524288 ≤ j ∧ j < 524290 ∨ 786432 ≤ j ∧ j < 786434 ∨
    983434 ≤ j ∧ j < 983780 ∨ 1048448 ≤ j ∧ j < 1048477 ∨
    1048480 ≤ j ∧ j < 1048488 ∨ 1048512 ≤ j ∧ j < 1048530 ∨
    1048560 ≤ j ∧ j < 1048576))

theorem physical (t : K) (first j : Nat) (h : first ≤ 524288) (hj : j < 1048576) :
    series t (forbidden first) j = if exclude first j then t^j else 0 := by
  simp only [series,band,forbidden,exclude,decide_eq_true_eq]
  grind

theorem masked (y : Nat → K) (t : K) (first n : Nat) (h : first ≤ 524288)
    (hn : n ≤ 1048576) :
    dot y (series t (forbidden first)) n =
    ev (words (fun j => if exclude first j then y j else 0) n) t := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [dot,words,ev,ih (by omega),physical t first n h (by omega)]
    split <;> grind

end Gap.Interval
#print axioms Gap.Interval.product
#print axioms Gap.Interval.prefix_scan
#print axioms Gap.Interval.prefix_mle
#print axioms Gap.Interval.interval_mle
#print axioms Gap.Interval.ranges_mle
#print axioms Gap.Interval.combined_mle
#print axioms Gap.Interval.combined_dot
#print axioms Gap.Interval.wired
#print axioms Gap.Interval.skip_low
#print axioms Gap.Interval.reader
#print axioms Gap.Interval.complement
#print axioms Gap.Interval.physical
#print axioms Gap.Interval.masked
