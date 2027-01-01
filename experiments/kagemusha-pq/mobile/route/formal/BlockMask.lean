import JointMask
import Weights

/-!
A block of 18 independent base words in X. Everything is evaluated at
fixed challenges. The coefficient identity for the high part uses
H_j(t) = sum over l < j of chi_l t^(j-1-l). In the matrix the rows for
P come first, then H, then the two coordinates of the low fold delta.
-/
namespace Gap.BlockMask
open Lean.Grind
open JointMask (Sample Triple Component)

variable {F E K : Type} [Field F] [Field E] [Field K]

/-- Reverse the weights strictly before this coefficient. -/
def hist (w : Nat → E) (t : E) (j : Nat) :=
  total (fun l => w l * t^(j-1-l)) j

theorem hist_step (w : Nat → E) (t : E) (j : Nat) :
    hist w t (j+1) = w j + t * hist w t j := by
  unfold hist
  rw [total, Nat.add_sub_cancel, Nat.sub_self, Semiring.pow_zero, ← total_scaled]
  have h : total (fun i => w i * t^(j-i)) j =
      total (fun i => t * (w i * t^(j-1-i))) j := by
    apply total_congr
    intro i hi
    rw [show j-i = (j-1-i)+1 by omega, Semiring.pow_succ]
    grind
  rw [h]
  grind

/-- For X at index s+j, only weights strictly below s+j enter V.
    This splits that contribution at the start of the aligned block. -/
theorem hist_split (w c : Nat → E) (a t : E) (s j : Nat)
    (h : ∀ i, i < j → w (s+i) = a*c i) :
    hist w t (s+j) = hist w t s * t^j + a * hist c t j := by
  induction j with
  | zero => simp only [Nat.add_zero, Semiring.pow_zero, hist, total]; grind
  | succ j ih =>
    rw [Nat.add_succ, hist_step, hist_step c, h _ (by omega),
      ih (fun i hi => h i (by omega)), Semiring.pow_succ]
    grind

abbrev Block (F : Type) := Fin 18 → F
abbrev Matrix (F : Type) := Fin 18 → Block F

def sum (l : List (Fin 18)) (f : Block F) : F :=
  match l with
  | [] => 0
  | i :: k => f i + sum k f

def all := List.finRange 18

def transform (A : Matrix F) (p : Block F) : Block F :=
  fun i => sum all (fun j => A i j * p j)

def coeff (A : Matrix F) (i k : Fin 18) := A k i * (A i i)⁻¹

def eliminate (A : Matrix F) (i : Fin 18) : Matrix F :=
  fun k j => A k j - coeff A i k * A i j

/-- Only entries in the remaining square are ever read. Rust updates
exactly those entries. No row swaps or implicit choice of pivot occur. -/
def pivots (A : Matrix F) : List (Fin 18) → Prop
  | [] => True
  | i :: l => A i i ≠ 0 ∧ pivots (eliminate A i) l

def rhs (A : Matrix F) (i : Fin 18) (b : Block F) : Block F :=
  fun k => b k - coeff A i k * b i

def rowEval (A : Matrix F) (l : List (Fin 18)) (p : Block F) (k : Fin 18) :=
  sum l (fun j => A k j * p j)

def solves (A : Matrix F) (l : List (Fin 18)) (p b : Block F) :=
  ∀ k ∈ l, rowEval A l p k = b k

private theorem congr_row (A : Matrix F) (l : List (Fin 18)) (p q : Block F)
    (h : ∀ j ∈ l, p j = q j) (k : Fin 18) : rowEval A l p k = rowEval A l q k := by
  unfold rowEval
  induction l with
  | nil => rfl
  | cons j l ih =>
    rw [sum, sum, h j (by simp), ih (fun i hi => h i (by simp [hi]))]

private theorem row_sub (A : Matrix F) (l : List (Fin 18)) (p : Block F)
    (i k : Fin 18) :
    rowEval (eliminate A i) l p k = rowEval A l p k - coeff A i k * rowEval A l p i := by
  unfold rowEval
  induction l with
  | nil => simp only [sum]; grind
  | cons j l ih =>
    simp only [sum, ih]
    unfold eliminate
    grind

private theorem split_row (A : Matrix F) (l : List (Fin 18)) (p : Block F) (i : Fin 18)
    (h : A i i ≠ 0) (k : Fin 18) :
    rowEval (eliminate A i) l p k =
      rowEval A (i::l) p k - coeff A i k * rowEval A (i::l) p i := by
  have inv := Field.mul_inv_cancel h
  rw [row_sub]
  simp only [rowEval, sum, coeff]
  grind

private theorem step_solves (A : Matrix F) (l : List (Fin 18)) (p b : Block F)
    (i : Fin 18) (h : A i i ≠ 0) :
    solves A (i::l) p b ↔ A i i * p i + rowEval A l p i = b i ∧
      solves (eliminate A i) l p (rhs A i b) := by
  constructor
  · intro hp
    refine ⟨hp i (by simp), ?_⟩
    intro k hk
    rw [split_row _ _ _ _ h, hp k (by simp [hk]), hp i (by simp), rhs]
  · rintro ⟨head, rest⟩ k hk
    change rowEval A (i::l) p i = b i at head
    rcases List.mem_cons.mp hk with eq|mem
    · subst k
      exact head
    · have g := rest k mem
      rw [split_row _ _ _ _ h, head, rhs] at g
      grind

private theorem unique (l : List (Fin 18)) (nl : l.Nodup) (A : Matrix F)
    (h : pivots A l) (b : Block F) :
    ∃ p, solves A l p b ∧ ∀ q, solves A l q b → ∀ k ∈ l, q k = p k := by
  induction l generalizing A b with
  | nil => exact ⟨fun _ => 0, by simp [solves], by simp⟩
  | cons i l ih =>
    obtain ⟨absent,nd⟩ := List.nodup_cons.mp nl
    obtain ⟨hn,hs⟩ := h
    obtain ⟨x,hx,ux⟩ := ih nd (eliminate A i) hs (rhs A i b)
    let p : Block F := fun j =>
      if j = i then (b i - rowEval A l x i) / A i i else x j
    have agrees (j : Fin 18) (hj : j ∈ l) : p j = x j := by
      have ne : j ≠ i := fun eq => absent (eq ▸ hj)
      exact if_neg ne
    have top : A i i * p i + rowEval A l p i = b i := by
      rw [congr_row A l p x agrees]
      simp only [p, if_true]
      have hd := Field.div_mul_cancel (x := b i - rowEval A l x i) hn
      grind
    refine ⟨p, (step_solves A l p b i hn).mpr ⟨top, ?_⟩, ?_⟩
    · intro k hk
      rw [congr_row _ _ _ x agrees, hx k hk]
    · intro q hq
      obtain ⟨hq0,hqr⟩ := (step_solves A l q b i hn).mp hq
      have tail (j : Fin 18) (hj : j ∈ l) : q j = p j :=
        (ux q hqr j hj).trans (agrees j hj).symm
      intro k hk
      rcases List.mem_cons.mp hk with eq|mem
      · subst k
        rw [congr_row _ _ _ _ tail] at hq0
        have hi := Field.mul_inv_cancel hn
        grind
      · exact tail k mem

theorem pivot_bijection (A : Matrix F) (h : pivots A all) :
    Function.Injective (transform A) ∧ Function.Surjective (transform A) := by
  constructor
  · intro p q eq
    obtain ⟨x,_,u⟩ := unique all (by decide) A h (transform A q)
    funext i
    have mem : i ∈ all := List.mem_finRange i
    exact (u p (fun k _ => congrFun eq k) i mem).trans (u q (fun _ _ => rfl) i mem).symm
  · intro b
    obtain ⟨p,hp,_⟩ := unique all (by decide) A h b
    exact ⟨p, funext fun i => hp i (List.mem_finRange i)⟩

private theorem component_zero {up : F → E} (c : Component up) : c.get 0 = 0 := by
  have h := c.add 0 0
  have e : (0 : E) + 0 = 0 := by grind
  rw [e] at h
  grind

private theorem project {up : F → E} (c : Component up) (p : Block F) (m : Block E)
    (l : List (Fin 18)) :
    c.get (sum l (fun j => m j * up (p j))) =
      sum l (fun j => c.get (m j) * p j) := by
  induction l with
  | nil => exact component_zero c
  | cons i l ih => simp only [sum, c.add, c.scale, ih]

/-- The block's contribution to V(t) is the old prefix times P(t)
    plus the upper basis weight times H(t). -/
theorem block_split (w c : Nat → E) (a t : E) (s : Nat)
    (h : ∀ i, i < 18 → w (s+i) = a*c i) (p : Block E) (l : List (Fin 18)) :
    sum l (fun j => hist w t (s+j.val) * p j) =
      hist w t s * sum l (fun j => t^j.val * p j) +
      a * sum l (fun j => hist c t j.val * p j) := by
  induction l with
  | nil => simp only [sum]; grind
  | cons j l ih =>
    simp only [sum]
    rw [hist_split w c a t s j.val (fun i hi => h i (Nat.lt_trans hi j.isLt)), ih]
    grind

abbrev Low (E K : Type) := Triple E K × Triple E K × E

variable (s : Sample F E K)

/-- The three values of P, three values of H, and delta. -/
def column (w : Nat → E) (lift : E → K) (i : Fin 18) : Low E K :=
  ((s.u^i.val, s.v^i.val, s.t^i.val),
    (hist w s.u i.val, hist w s.v i.val, hist (lift ∘ w) s.t i.val), w i.val)

def read (b : Low E K) : Block F := fun i =>
  if h : i.val < 8 then s.coords b.1 ⟨i.val, h⟩
  else if k : i.val < 16 then s.coords b.2.1 ⟨i.val-8, by omega⟩
  else (s.ce ⟨i.val-16, by omega⟩).get b.2.2

def matrix (w : Nat → E) (lift : E → K) : Matrix F :=
  fun i j => read s (column s w lift j) i

def evalTriple (b : Block (Triple E K)) (x : Block F) : Triple E K :=
  (sum all (fun j => (b j).1 * s.toE (x j)),
   sum all (fun j => (b j).2.1 * s.toE (x j)),
   sum all (fun j => (b j).2.2 * s.toK (x j)))

def low (w : Nat → E) (lift : E → K) (x : Block F) : Low E K :=
  (evalTriple s (fun j => (column s w lift j).1) x,
   evalTriple s (fun j => (column s w lift j).2.1) x,
   sum all (fun j => w j.val * s.toE (x j)))

private theorem projectTriple (b : Block (Triple E K)) (x : Block F) (i : Fin 8) :
    s.coords (evalTriple s b x) i = sum all (fun j => s.coords (b j) i * x j) := by
  have e : ∀ j : Fin 8, j=0 ∨ j=1 ∨ j=2 ∨ j=3 ∨ j=4 ∨ j=5 ∨ j=6 ∨ j=7 := by decide
  rcases e i with h|h|h|h|h|h|h|h <;> rw [h] <;> apply project

theorem linear (w : Nat → E) (lift : E → K) (x : Block F) :
    read s (low s w lift x) = transform (matrix s w lift) x := by
  funext i
  by_cases h : i.val < 8
  · simp only [transform, matrix, read, dif_pos h, low, projectTriple]
  by_cases k : i.val < 16
  · simp only [transform, matrix, read, dif_neg h, dif_pos k, low, projectTriple]
  · simp only [transform, matrix, read, dif_neg h, dif_neg k, low]
    apply project

/-- Coordinate faithfulness is the standard basis hypothesis on E and K. -/
theorem read_injective (faithful : Function.Injective s.coords) :
    Function.Injective (read s) := by
  rintro ⟨p,h,d⟩ ⟨q,j,e⟩ eq
  have hp : p = q := by
    apply faithful
    funext i
    have a := congrFun eq ⟨i.val, by omega⟩
    simpa only [read, dif_pos i.isLt] using a
  have hh : h = j := by
    apply faithful
    funext i
    have a := congrFun eq ⟨8 + i.val, by omega⟩
    have hn : ¬8 + i.val < 8 := by omega
    have hk : 8 + i.val < 16 := by omega
    simpa only [read, dif_neg hn, dif_pos hk, Nat.add_sub_cancel_left] using a
  have hd : d = e := by
    have a := congrFun eq 16
    have b := congrFun eq 17
    change (s.ce 0).get d = (s.ce 0).get e at a
    change (s.ce 1).get d = (s.ce 1).get e at b
    suffices (d,d,s.t) = (e,e,s.t) from congrArg Prod.fst this
    apply faithful
    funext i
    have e8 : ∀ k : Fin 8, k=0 ∨ k=1 ∨ k=2 ∨ k=3 ∨ k=4 ∨ k=5 ∨ k=6 ∨ k=7 := by decide
    rcases e8 i with z|z|z|z|z|z|z|z <;> rw [z] <;> first | rfl | exact a | exact b
  rw [hp, hh, hd]

theorem low_bijective (w : Nat → E) (lift : E → K)
    (faithful : Function.Injective s.coords) (h : pivots (matrix s w lift) all) :
    Function.Injective (low s w lift) ∧ Function.Surjective (low s w lift) := by
  obtain ⟨inj,sur⟩ := pivot_bijection _ h
  constructor
  · intro a b hab
    apply inj
    rw [← linear, ← linear, hab]
  · intro y
    obtain ⟨x,hx⟩ := sur (read s y)
    refine ⟨x, read_injective s faithful ?_⟩
    rw [linear, hx]

end Gap.BlockMask

#print axioms Gap.BlockMask.hist_split
#print axioms Gap.BlockMask.block_split
#print axioms Gap.BlockMask.pivot_bijection
#print axioms Gap.BlockMask.low_bijective
