import MiddleUnique

/-!
One diagonal projection for three length-n arrays with arbitrary weights.
Arrays and weights are already embedded into one field. All data, including
both proposed halves and the target, stay fixed as z ranges over the test
set. The check compares a single scalar. Nothing here authenticates that
scalar, binds the inputs, samples z or establishes hiding.
-/
namespace Gap.StackDiagonal
open Lean.Grind
variable {K : Type} [Field K]

/-- Channel 1 of the four-block table is identically zero on both sides.
    W0, W2, W3 include the complete public correction. -/
structure Batch (K : Type) where
  Y : Nat → K
  U : Nat → K
  V : Nat → K
  W0 : Nat → K
  W2 : Nat → K
  W3 : Nat → K

/-- Reversed coefficients in ascending powers. -/
theorem reverse (w : Nat → K) (n : Nat) (z : K) :
    ev (weights w n) z = total (fun i => w i * z^(n-1-i)) n :=
  reverse_eval w z n n

/-- The three public factors admit evaluation through the same
    reciprocal site. Only the checked inverse relation is required. -/
theorem reciprocal (w : Nat → K) (n : Nat) (z a : K) (inv : z*a = 1) :
    z * ev (weights w n) z = z^n * ev (words w n) a := by
  have cancel (i : Nat) : z^i*a^i = 1 := by
    induction i with
    | zero => simp only [Semiring.pow_zero]; grind
    | succ i ih =>
      rw [Semiring.pow_succ,Semiring.pow_succ]
      grind
  have part (m : Nat) (le : m ≤ n) :
      z * ev (reversePrefix w n m) z = z^n * ev (words w m) a := by
    induction m with
    | zero => simp only [reversePrefix,words,ev]; grind
    | succ i ih =>
      have keep := ih (by omega)
      have power : z^n * a^i = z * z^(n-1-i) := by
        have e : z^n = z^(n-1-i+1)*z^i := by
          rw [← Semiring.pow_add, show n-1-i+1+i = n by omega]
        rw [e, Semiring.pow_succ]
        have := cancel i
        grind
      rw [reversePrefix, words, ev, ev]
      grind
  exact part n (Nat.le_refl n)

private theorem inside (x : Nat → K) (n j : Nat) (hj : j < n) :
    coeff (words x n) j = x j := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [words,coeff]
    by_cases h : n = j
    · subst j
      rw [if_pos rfl, coeff_absent (below_words x n)]
      grind
    · rw [if_neg h, ih (by omega)]
      grind

private theorem constant (p : Polynomial K) : ev p 0 = coeff p 0 := by
  have e := divided_coeff p 0 0
  rw [if_pos rfl] at e
  grind

private theorem low_coeff (p : Polynomial K) (n j : Nat) (hj : j < n) :
    coeff (low p n) j = coeff p j := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    by_cases h : a.1 < n
    · simp [low,coeff,h] at ih ⊢
      rw [ih]
    · have : a.1 ≠ j := by omega
      simp [low,coeff,h,this] at ih ⊢
      grind

/-- Densify a list of monomials, adding repeated exponents. -/
private theorem dense (n : Nat) (p : Polynomial K) (z : K) (h : below p n) :
    ev (words (coeff p) n) z = ev p z := by
  induction n generalizing p with
  | zero =>
    cases p with
    | nil => rfl
    | cons a p => exact False.elim (Nat.not_lt_zero _ (h a (by simp)))
  | succ n ih =>
    have hi : high p n = [] := by
      have empty : p.filter (fun a => decide (n < a.1)) = [] := by
        apply List.filter_eq_nil_iff.mpr
        intro a ha
        have := h a ha
        rw [decide_eq_true_eq]
        omega
      rw [high, empty, List.map_nil]
    have under (m : Nat) (le : m ≤ n) :
        words (coeff p) m = words (coeff (low p n)) m := by
      induction m with
      | zero => rfl
      | succ m step =>
        rw [words,words,low_coeff _ _ _ le,step (by omega)]
    rw [words, ev, under _ (Nat.le_refl n), ih _ (below_low _ _)]
    have eq := split_eval p n z
    rw [hi,ev] at eq
    grind

namespace Batch
variable (b : Batch K) (n : Nat)

/-- X times the sum of the three products with reversed weights. -/
def body := Direct.body b.Y b.W0 n ++ Direct.body b.U b.W2 n ++ Direct.body b.V b.W3 n
def dots := dot b.Y b.W0 n + dot b.U b.W2 n + dot b.V b.W3 n

theorem pivot : coeff (b.body n) n =
    dot b.Y b.W0 n + dot b.U b.W2 n + dot b.V b.W3 n := by
  simp only [body,coeff_append,Direct.body_pivot]

theorem degree : below (b.body n) (2*n) :=
  below_append (below_append (Direct.body_degree _ _ _) (Direct.body_degree _ _ _))
    (Direct.body_degree _ _ _)

def lower := coeff (low (b.body n) n)
def upper := coeff (high (b.body n) n)

theorem strict : below (high (b.body n) n) (n-1) := by
  intro t ht
  obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
  have := b.degree n s (List.mem_filter.mp hs).1
  have gt : n < s.1 := of_decide_eq_true (List.mem_filter.mp hs).2
  dsimp
  omega

theorem ends (pos : 0 < n) : b.lower n 0 = 0 ∧ b.upper n (n-1) = 0 := by
  refine ⟨?_, coeff_absent (b.strict n)⟩
  rw [lower,low_coeff _ _ _ pos]
  simp only [body,coeff_append,Direct.body,shift_product,coeff_shift (show 0 < 1 by decide)]
  grind

def read (z : K) :=
  z * ev (weights b.W0 n) z * ev (words b.Y n) z +
  z * ev (weights b.W2 n) z * ev (words b.U n) z +
  z * ev (weights b.W3 n) z * ev (words b.V n) z

theorem evaluate (z : K) : b.read n z = ev (b.body n) z := by
  simp only [read,body,Direct.body,ev_append,ev_product,ev_shift]
  grind

/-- The field equation uses two length-n vectors and a single public target. -/
def pass (P Q : Nat → K) (T z : K) : Prop :=
    b.read n z - ev (words P n) z - z^(n+1)*ev (words Q n) z = z^n*T

/-- Combine the lanes before taking one geometric dot. The two
    additional arrays enter with coefficients -1 and -z^(n+1). -/
def combined (P Q : Nat → K) (z : K) (i : Nat) :=
  z * ev (weights b.W0 n) z * b.Y i +
  z * ev (weights b.W2 n) z * b.U i +
  z * ev (weights b.W3 n) z * b.V i - P i - z^(n+1)*Q i

theorem single (P Q : Nat → K) (T z : K) :
    b.pass n P Q T z ↔ dot (b.combined n P Q z) (fun i => z^i) n = z^n*T := by
  have step (m : Nat) :
      dot (b.combined n P Q z) (fun i => z^i) m =
      z * ev (weights b.W0 n) z * ev (words b.Y m) z +
      z * ev (weights b.W2 n) z * ev (words b.U m) z +
      z * ev (weights b.W3 n) z * ev (words b.V m) z -
      ev (words P m) z - z^(n+1)*ev (words Q m) z := by
    induction m with
    | zero => simp only [words,ev,dot]; grind
    | succ m ih =>
      rw [dot,ih,combined]
      simp only [words,ev]
      grind
  rw [step n,pass,read]

theorem honest (z : K) : b.pass n (b.lower n) (b.upper n) (b.dots n) z := by
  have eq := split_eval (b.body n) n z
  have highLength := below_mono (b.strict n) (Nat.sub_le n 1)
  rw [b.pivot] at eq
  rw [pass,b.evaluate,lower,upper,dense _ _ _ (below_low _ _),dense _ _ _ highLength,dots]
  grind

/-- A formal identity forces the target without evaluating at any site. -/
theorem force (P Q : Nat → K) (T : K)
    (eq : ∀ j, coeff (b.body n) j = coeff (assemble (words P n) (words Q n) n T) j) :
    T = b.dots n := by
  have h := eq n
  simp only [b.pivot,assemble,coeff_append,coeff_absent (below_words P n),
    coeff_shift (Nat.lt_succ_self n),coeff,if_true] at h
  unfold dots
  grind

/-- The determining-set lemmas also fix every coordinate in the two halves. -/
def exactSplit (P Q : Nat → K) (T : K) : Prop :=
  T = b.dots n ∧ (∀ j, j < n → P j = b.lower n j) ∧ (∀ j, j < n → Q j = b.upper n j)

variable {P Q : Nat → K} {T : K} {xs : List K}

/-- k bounds the high half after dropping any known trailing zero. -/
private theorem determine (k : Nat) (hk : n-1 ≤ k)
    (trim : ∀ z, ev (words Q n) z = ev (words Q k) z)
    (same : ∀ j, j < n → coeff (words Q k) j = Q j)
    (nd : xs.Nodup) (enough : n+1+k ≤ xs.length) (tests : ∀ z ∈ xs, b.pass n P Q T z) :
    b.exactSplit n P Q T := by
  have agree : ∀ z ∈ xs, ev (assemble (words P n) (words Q k) n T) z =
      ev (assemble (low (b.body n) n) (high (b.body n) n) n (b.dots n)) z := by
    intro z hz
    have got := tests z hz
    rw [pass,b.evaluate,trim] at got
    have eq := split_eval (b.body n) n z
    rw [b.pivot] at eq
    simp only [assemble,dots,ev_append,ev_shift,ev]
    grind
  obtain ⟨ht,hl,hh⟩ := MiddleFold.unique n k _ _ _ _ T (b.dots n)
    (below_words P n) (below_words Q k) (below_low _ _) (below_mono (b.strict n) hk)
    xs nd enough agree
  exact ⟨ht,fun j hj => (inside P n j hj).symm.trans (hl j),
    fun j hj => (same j hj).symm.trans (hh j)⟩

theorem unrestricted (nd : xs.Nodup) (enough : 2*n < xs.length)
    (tests : ∀ z ∈ xs, b.pass n P Q T z) :
    b.exactSplit n P Q T :=
  b.determine n n (Nat.sub_le n 1) (fun _ => rfl) (inside Q n) nd (by omega) tests

/-- Counting zero as an available challenge, a zero final Q entry
    saves one degree even when P is unrestricted. -/
theorem trimmed (pos : 0 < n) (last : Q (n-1) = 0)
    (nd : xs.Nodup) (enough : 2*n ≤ xs.length) (tests : ∀ z ∈ xs, b.pass n P Q T z) :
    b.exactSplit n P Q T := by
  apply b.determine n (n-1) (Nat.le_refl _) _ _ nd (by omega) tests
  · intro z
    cases n with
    | zero => omega
    | succ m =>
      change Q m = 0 at last
      rw [words,ev,last,Nat.add_sub_cancel]
      grind
  · intro j hj
    by_cases small : j < n-1
    · exact inside _ _ _ small
    · rw [show j = n-1 by omega,coeff_absent (below_words Q _),last]

/-- With P₀ fixed to zero the identity always holds at zero. -/
theorem at_zero (pos : 0 < n) (first : P 0 = 0) : b.pass n P Q T 0 := by
  rw [pass,read,constant (words P n),inside _ _ _ pos,first]
  cases n with
  | zero => omega
  | succ m =>
    simp only [Semiring.pow_succ]
    grind

/-- Adding the forced root at zero requires no additional test. -/
theorem nonzero (pos : 0 < n) (first : P 0 = 0) (last : Q (n-1) = 0)
    (nd : xs.Nodup) (nz : 0 ∉ xs) (enough : 2*n-2 < xs.length)
    (tests : ∀ z ∈ xs, b.pass n P Q T z) : b.exactSplit n P Q T := by
  apply b.trimmed n pos last (List.nodup_cons.mpr ⟨nz,nd⟩)
  · rw [List.length_cons]
    omega
  · intro z hz
    rcases List.mem_cons.mp hz with rfl|mem
    · exact b.at_zero n pos first
    · exact tests z mem

theorem unrestricted_bound (wrong : T ≠ b.dots n) (nd : xs.Nodup)
    (tests : ∀ z ∈ xs, b.pass n P Q T z) : xs.length ≤ 2*n :=
  Nat.le_of_not_lt (fun many => wrong (b.unrestricted n nd many tests).1)

theorem all_bound (pos : 0 < n) (last : Q (n-1) = 0) (wrong : T ≠ b.dots n)
    (nd : xs.Nodup) (tests : ∀ z ∈ xs, b.pass n P Q T z) : xs.length ≤ 2*n-1 := by
  have : ¬2*n ≤ xs.length := fun many => wrong (b.trimmed n pos last nd many tests).1
  omega

theorem nonzero_bound (pos : 0 < n) (first : P 0 = 0) (last : Q (n-1) = 0)
    (wrong : T ≠ b.dots n) (nd : xs.Nodup) (nz : 0 ∉ xs)
    (tests : ∀ z ∈ xs, b.pass n P Q T z) : xs.length ≤ 2*n-2 :=
  Nat.le_of_not_lt (fun many => wrong (b.nonzero n pos first last nd nz many tests).1)

theorem physical (first : P 0 = 0) (last : Q (2^20-1) = 0)
    (wrong : T ≠ b.dots (2^20)) (nd : xs.Nodup) (nz : 0 ∉ xs)
    (tests : ∀ z ∈ xs, b.pass (2^20) P Q T z) : xs.length ≤ 2097150 :=
  b.nonzero_bound (2^20) (by decide) first last wrong nd nz tests

end Batch
end Gap.StackDiagonal
#print axioms Gap.StackDiagonal.reverse
#print axioms Gap.StackDiagonal.Batch.pivot
#print axioms Gap.StackDiagonal.Batch.degree
#print axioms Gap.StackDiagonal.Batch.strict
#print axioms Gap.StackDiagonal.Batch.ends
#print axioms Gap.StackDiagonal.Batch.evaluate
#print axioms Gap.StackDiagonal.reciprocal
#print axioms Gap.StackDiagonal.Batch.single
#print axioms Gap.StackDiagonal.Batch.honest
#print axioms Gap.StackDiagonal.Batch.force
#print axioms Gap.StackDiagonal.Batch.unrestricted
#print axioms Gap.StackDiagonal.Batch.trimmed
#print axioms Gap.StackDiagonal.Batch.at_zero
#print axioms Gap.StackDiagonal.Batch.nonzero
#print axioms Gap.StackDiagonal.Batch.unrestricted_bound
#print axioms Gap.StackDiagonal.Batch.all_bound
#print axioms Gap.StackDiagonal.Batch.nonzero_bound
#print axioms Gap.StackDiagonal.Batch.physical
