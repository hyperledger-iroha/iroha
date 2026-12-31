import DetachedMask

/-!
What a zero-weight aligned block can contribute to the terminal
sumcheck. The two per-pair contributions are the left product and
the quadratic coefficient. The low bits fold first.
-/
namespace Gap.BlockMask
open Lean.Grind
variable {F E : Type} [Field E]

def start := 2^20 - 64
def region (n : Nat) := start ≤ n ∧ n < start + 32

/-- We use an additive perturbation supported exactly where the new
    base pads are inserted. -/
def perturb (p : Block E) (l : List (Fin 18)) (i : Nat) :=
  sum l (fun j => if start + j.val = i then p j else 0)

private theorem outside (p : Block E) (l : List (Fin 18)) (i : Nat) (h : ¬region i) :
    perturb p l i = 0 := by
  unfold perturb
  induction l with
  | nil => rfl
  | cons j l ih =>
    have ne : start+j.val ≠ i := by unfold region at h; omega
    rw [sum, if_neg ne, ih]
    grind

def folded (r x : Nat → E) (k i : Nat) :=
  total (fun j => x (2^k*i+j) * chi r k j) (2^k)

private theorem folded_zero (r x : Nat → E) (k i : Nat)
    (hx : ∀ j, j < 2^k → x (2^k*i+j) = 0) : folded r x k i = 0 := by
  suffices ∀ m, m ≤ 2^k → total (fun j => x (2^k*i+j) * chi r k j) m = 0 from
    this (2^k) (Nat.le_refl _)
  intro m
  induction m with
  | zero => intro; rfl
  | succ m ih =>
    intro hm
    rw [total, hx m (by omega), ih (by omega)]
    grind

/-- A transition from level k to k+1 really interpolates the two
    adjacent values as a multilinear fold. -/
theorem step_fold (r x : Nat → E) (k i : Nat) :
    folded r x (k+1) i =
      (1 - r k)*folded r x k (2*i) + r k*folded r x k (2*i+1) := by
  unfold folded
  rw [chi, Nat.pow_succ, Nat.mul_assoc, Nat.mul_two (2^k), total_split]
  rw [← total_scaled, ← total_scaled]
  congr 1
  · apply total_congr
    intro j hj
    simp only [extend, if_pos hj]
    grind
  · apply total_congr
    intro j _
    simp only [extend, if_neg (show ¬ 2^k+j < 2^k by omega), Nat.add_sub_cancel_left]
    rw [Nat.mul_add, Nat.mul_one, Nat.add_assoc]
    grind

def pair (x y a b : E) := (x*a, (y-x)*(b-a))

private theorem paired (k i : Nat) (hk : k < 5) :
    (∀ d j, d < 2 → j < 2^k → region (2^k*(2*i+d)+j)) ∨
    (∀ d j, d < 2 → j < 2^k → ¬ region (2^k*(2*i+d)+j)) := by
  have cases : k=0 ∨ k=1 ∨ k=2 ∨ k=3 ∨ k=4 := by omega
  by_cases h : region (2^k*(2*i))
  · left
    intro d j hd hj
    unfold region start at *
    rcases cases with e|e|e|e|e <;> subst k <;> omega
  · right
    intro d j hd hj
    unfold region start at *
    rcases cases with e|e|e|e|e <;> subst k <;> omega

/-- Each of the first five rounds is unchanged, pair by pair, for
    arbitrary values of the earlier challenges and unmasked wires. -/
theorem early (p : Block E) (r g : Nat → E) (hg : ∀ j, region j → g j = 0)
    (k i : Nat) (hk : k < 5) (x y : E) :
    let v := folded r (perturb p all) k
    let a := folded r g k (2*i)
    let b := folded r g k (2*i+1)
    pair (x+v (2*i)) (y+v (2*i+1)) a b = pair x y a b := by
  dsimp only
  rcases paired k i hk with inside | out
  · have z (d : Nat) (hd : d < 2) : folded r g k (2*i+d) = 0 :=
      folded_zero _ _ _ _ (fun j hj => hg _ (inside d j hd hj))
    rw [show folded r g k (2*i) = 0 from z 0 (by decide), z 1 (by decide)]
    simp only [pair, Prod.mk.injEq]
    grind
  · have z (d : Nat) (hd : d < 2) : folded r (perturb p all) k (2*i+d) = 0 :=
      folded_zero _ _ _ _ (fun j hj => outside _ _ _ (out d j hd hj))
    rw [show folded r (perturb p all) k (2*i) = 0 from z 0 (by decide), z 1 (by decide)]
    rw [show x+0 = x by grind, show y+0 = y by grind]
private theorem add_word (w : Nat → E) (p : Block E) (l : List (Fin 18))
    (a : Fin 18) (m : Nat) :
    total (fun i => perturb p (a::l) (start+i) * w i) m =
      (if a.val < m then w a.val * p a else 0) +
      total (fun i => perturb p l (start+i) * w i) m := by
  induction m with
  | zero => simp only [total, Nat.not_lt_zero, if_false]; grind
  | succ m ih =>
    simp only [total, ih]
    have hp : perturb p (a::l) (start+m) =
        (if a.val = m then p a else 0) + perturb p l (start+m) := by
      simp [perturb, sum]
    rw [hp]
    by_cases h : a.val = m
    · subst m
      rw [if_pos rfl, if_neg (Nat.lt_irrefl _), if_pos (Nat.lt_succ_self _)]
      grind
    · rw [if_neg h]
      by_cases h' : a.val < m
      · rw [if_pos h', if_pos (show a.val < m+1 by omega)]
        grind
      · rw [if_neg h', if_neg (show ¬a.val < m+1 by omega)]
        grind

private theorem inserted (w : Nat → E) (p : Block E) (l : List (Fin 18)) :
    total (fun i => perturb p l (start+i) * w i) 32 =
      sum l (fun j => w j.val * p j) := by
  induction l with
  | nil =>
    suffices ∀ m, total (fun i => perturb p [] (start+i) * w i) m = 0 from this 32
    intro m
    induction m with
    | zero => rfl
    | succ m ih =>
      rw [total, ih, show perturb p [] (start+m) = 0 from rfl]
      grind
  | cons a l ih =>
    rw [add_word, if_pos (show a.val < 32 by omega), ih, sum]

def changeAt (up : F → E) (m : Masks F) :=
  perturb (fun j => up (m.1 j)) all

theorem after_five (up : F → E) (r : Nat → E) (m : Masks F) (i : Nat) :
    folded r (changeAt up m) 5 i =
      if i = 2^15-2 then delta up (chi r 5) m else 0 := by
  by_cases hi : i = 2^15-2
  · subst i
    rw [if_pos rfl]
    exact inserted (chi r 5) (fun j => up (m.1 j)) all
  · rw [if_neg hi]
    apply folded_zero
    intro j hj
    apply outside
    unfold region start
    omega

theorem suffix (up : F → E) (r : Nat → E) (m n : Masks F)
    (h : delta up (chi r 5) m = delta up (chi r 5) n) (k i : Nat) :
    folded r (changeAt up m) (5+k) i = folded r (changeAt up n) (5+k) i := by
  induction k generalizing i with
  | zero => rw [Nat.add_zero, after_five, after_five, h]
  | succ k ih => rw [Nat.add_succ, step_fold, step_fold, ih, ih]

private theorem folded_add (r x y : Nat → E) (k i : Nat) :
    folded r (fun j => x j + y j) k i = folded r x k i + folded r y k i := by
  induction k generalizing i with
  | zero =>
    simp only [folded, Nat.pow_zero, total, chi]
    grind
  | succ k ih =>
    simp only [step_fold, ih]
    grind

def message (r x g : Nat → E) (k i : Nat) :=
  pair (folded r x k (2*i)) (folded r x k (2*i+1))
    (folded r g k (2*i)) (folded r g k (2*i+1))

/-- Equality before summing neighboring pair contributions. This
    includes every stage where two words are transmitted. The final
    direct low value is covered by suffix at k=14, i=0. -/
theorem same_message (up : F → E) (r x g : Nat → E) (hg : ∀ j, region j → g j = 0)
    (m n : Masks F) (h : delta up (chi r 5) m = delta up (chi r 5) n) (k i : Nat) :
    message r (fun j => x j + changeAt up m j) g k i =
    message r (fun j => x j + changeAt up n j) g k i := by
  simp only [message, folded_add]
  by_cases hk : k < 5
  · unfold changeAt
    rw [early _ r g hg k i hk, early _ r g hg k i hk]
  · obtain ⟨a,ha⟩ := Nat.exists_eq_add_of_le (show 5 ≤ k by omega)
    rw [ha, suffix up r m n h, suffix up r m n h]

end Gap.BlockMask

#print axioms Gap.BlockMask.step_fold
#print axioms Gap.BlockMask.early
#print axioms Gap.BlockMask.after_five
#print axioms Gap.BlockMask.suffix
#print axioms Gap.BlockMask.same_message
