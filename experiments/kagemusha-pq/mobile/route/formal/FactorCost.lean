import FaceRank
import ArityBound

/-!
Communication for a specific dense sumcheck encoding after stripping a
public factor. Each round groups g binary axes, including r physical index
bits, into one k = 2^g node interpolant. The product reserves slots through
degree 2(k-1). Removing a degree d factor and omitting one coefficient
charges 2(k-1)-d fixed-width elements, even when some are zero.

The degree restrictions below are hypotheses on the actual rounds. In
particular the extra restriction before the final index round must be
established separately. This accounting says nothing about the existence
of factors, other encodings, commitments, authentication or security.
-/
namespace Gap.FactorCost

structure Round where
  g : Nat
  r : Nat
  d : Nat

def Round.k (a : Round) := 2^a.g
def Round.slots (a : Round) := 2*(a.k-1)-a.d

def sum (f : Round → Nat) : List Round → Nat
  | [] => 0
  | a :: rest => f a + sum f rest

def axes := sum Round.g
def indices := sum Round.r

/-- A list represents any ordered partition by its round sizes. The
    degree upper bound is stricter precisely for index rounds followed
    by at least one later index bit, regardless of intervening selectors. -/
def valid : List Round → Prop
  | [] => True
  | a :: rest =>
    1 ≤ a.g ∧ a.r ≤ a.g ∧ a.d ≤ a.k-1 ∧
    (0 < a.r → 0 < indices rest → a.d ≤ a.k-2) ∧ valid rest

/-- Charge the entire transcript, or discard selector-only rounds. -/
def charge (full : Bool) (a : Round) :=
  if a.r = 0 ∧ full = false then 0 else a.slots

def elements (full : Bool) := sum (charge full)
def bytes (full : Bool) (rs : List Round) (width : Nat) := elements full rs * width

/-- Before allowing the single final-index discount, an index round
    costs at least k and a charged selector-only round at least k-1. -/
def floorSlots (full : Bool) (a : Round) :=
  if a.r = 0 then (if full then a.k-1 else 0) else a.k

theorem grouping (g : Nat) : 2*g ≤ 2^g := by
  induction g with
  | zero => decide
  | succ n ih =>
    rw [Nat.pow_succ]
    by_cases h : n = 0
    · subst n
      decide
    · omega

/-- At most one discount, for the last round containing an index bit. -/
theorem discount (full : Bool) (rs : List Round) (h : valid rs) :
    sum (floorSlots full) rs ≤ elements full rs + (if 0 < indices rs then 1 else 0) := by
  induction rs with
  | nil => simp [elements, indices, sum]
  | cons a rest ih =>
    obtain ⟨hg, _, hd, strict, tail⟩ := h
    have hk : 2*a.g ≤ a.k := grouping _
    have next := ih tail
    have counts : indices (a :: rest) = a.r + indices rest := rfl
    have costs : elements full (a :: rest) = charge full a + elements full rest := rfl
    rw [sum, counts, costs]
    rw [charge, Round.slots, floorSlots]
    by_cases none : a.r = 0
    · cases full <;> simp only [none, Nat.zero_add, true_and, Bool.false_eq_true,
        Bool.true_eq_false, if_true, if_false] <;> omega
    · simp only [none, false_and, if_false]
      rw [if_pos (show 0 < a.r + indices rest by omega)]
      by_cases later : 0 < indices rest
      · have := strict (by omega) later
        rw [if_pos later] at next
        omega
      · rw [if_neg later] at next
        omega

theorem bit_cost (full : Bool) (rs : List Round) (h : valid rs) :
    (if full then axes rs + indices rs else 2*indices rs) ≤ sum (floorSlots full) rs := by
  induction rs with
  | nil => simp [axes, indices, sum]
  | cons a rest ih =>
    obtain ⟨hg, hr, _, _, tail⟩ := h
    have hk : 2*a.g ≤ a.k := grouping _
    have next := ih tail
    have countg : axes (a :: rest) = a.g + axes rest := rfl
    have countr : indices (a :: rest) = a.r + indices rest := rfl
    rw [sum, countg, countr]
    cases full <;> by_cases none : a.r = 0 <;>
      simp only [floorSlots, none, Bool.false_eq_true, if_true, if_false] at next ⊢ <;> omega

/-- Paying for selector-only rounds adds at least one per selector
    axis to the index-bit floor. Mixed groups need no separate rule. -/
theorem bounds (rs : List Round) (h : valid rs) :
    2*indices rs - 1 ≤ elements false rs ∧
    axes rs + indices rs - 1 ≤ elements true rs := by
  have i : 2*indices rs ≤ _ := Nat.le_trans (bit_cost false rs h) (discount false rs h)
  have a : axes rs + indices rs ≤ _ := Nat.le_trans (bit_cost true rs h) (discount true rs h)
  split at i <;> rename_i hpos
  · rw [if_pos hpos] at a
    omega
  · rw [if_neg hpos] at a
    omega

theorem physical (rs : List Round) (h : valid rs) (bits : indices rs = 20) :
    39 ≤ elements false rs ∧
    312 ≤ bytes false rs 8 ∧ 624 ≤ bytes false rs 16 ∧ 1248 ≤ bytes false rs 32 ∧
    ArityBound.available < bytes false rs 8 := by
  have := (bounds rs h).1
  unfold bytes ArityBound.available
  omega

theorem stack (rs : List Round) (h : valid rs) (bits : indices rs = 20) (all : axes rs = 22) :
    41 ≤ elements true rs ∧
    328 ≤ bytes true rs 8 ∧ 656 ≤ bytes true rs 16 ∧ 1312 ≤ bytes true rs 32 ∧
    ArityBound.available < bytes true rs 8 := by
  have := (bounds rs h).2
  unfold bytes ArityBound.available
  omega

/-- Tightness of these arithmetic assumptions only. The list posits
    degree one at both selector rounds and the last index round. This
    does not assert that any particular polynomial admits those factors. -/
theorem numerical :
    let rs : List Round := List.replicate 19 ⟨1,1,0⟩ ++ [⟨1,1,1⟩,⟨1,0,1⟩,⟨1,0,1⟩]
    valid rs ∧ indices rs = 20 ∧ axes rs = 22 ∧
      elements false rs = 39 ∧ elements true rs = 41 := by
  dsimp only
  refine ⟨?_, by decide +kernel⟩
  have add (n : Nat) (tail : List Round) (ok : valid tail) :
      valid (List.replicate n ⟨1,1,0⟩ ++ tail) := by
    induction n with
    | zero => exact ok
    | succ n ih =>
      rw [List.replicate_succ, List.cons_append, valid]
      exact ⟨by decide, by decide, by decide, fun _ _ => Nat.zero_le _, ih⟩
  apply add
  simp [valid, indices, sum, Round.k]

end Gap.FactorCost
#print axioms Gap.FactorCost.grouping
#print axioms Gap.FactorCost.discount
#print axioms Gap.FactorCost.bit_cost
#print axioms Gap.FactorCost.bounds
#print axioms Gap.FactorCost.physical
#print axioms Gap.FactorCost.stack
#print axioms Gap.FactorCost.numerical

/-!
A fixed-degree discount of k-1 in an index round leaves constant
quotients. On specialization to any Boolean choices for the other
bits, including all earlier interpolation nodes, the two relevant
rows must then be proportional. The model below allows all discounts
up to k-2 unconditionally. For the full discount it requires the row
factorization on one crossing pair outside (0,2), at all faces of that
pair, for three distinct values of η. No assumption about random
challenges, actual transcripts or other encodings enters this count.
-/
namespace Gap.FactorCost
open Lean.Grind
variable {K : Type} [Field K]

def rectangle (p : Nat → K) (a b c d : Nat) :=
  ∃ x y s u : K, p a = x*s ∧ p b = y*s ∧ p c = x*u ∧ p d = y*u

def proportional (w : Nat → K) (t : K) :=
  ∃ i j : Nat, i < j ∧ j < 20 ∧ (i ≠ 0 ∨ j ≠ 2) ∧
    ∀ k : Nat, k.testBit i = false → k.testBit j = false → k+2^i+2^j < 2^20 →
      ∃ xs : List K, xs.Nodup ∧ 3 ≤ xs.length ∧
        ∀ η ∈ xs, rectangle (Scoped.amend w 493655 t η) k (k+2^i) (k+2^j) (k+2^i+2^j)

theorem crossing (w : Nat → K) (t : K) (ht : t ≠ 0) : ¬ proportional w t := by
  rintro ⟨i,j,hij,hj,ok,faces⟩
  obtain ⟨k,ki,kj,bd,ex⟩ := FaceRank.exceptions w t ht i j hij hj ok
  obtain ⟨xs,nd,le,cs⟩ := faces k ki kj bd
  have h := ex xs nd (by
    intro η mem
    obtain ⟨x,y,s,u,ha,hb,hc,hd⟩ := cs η mem
    exact FaceRank.shared_factor _ _ _ _ _ x y s u ha hb hc hd)
  omega

def fixed (w : Nat → K) (t : K) : List Round → Prop
  | [] => True
  | a :: rest =>
    1 ≤ a.g ∧ a.r ≤ a.g ∧ a.d ≤ a.k-1 ∧
    (0 < a.r → 0 < indices rest → a.d = a.k-1 → proportional w t) ∧ fixed w t rest

theorem measured (w : Nat → K) (t : K) (ht : t ≠ 0) (rs : List Round)
    (h : fixed w t rs) : valid rs := by
  induction rs with
  | nil => trivial
  | cons a rest ih =>
    obtain ⟨hg,hr,hd,fac,tail⟩ := h
    refine ⟨hg,hr,hd,?_,ih tail⟩
    intro first later
    have neq : a.d ≠ a.k-1 := fun e => crossing w t ht (fac first later e)
    omega

theorem fixed_bytes (w : Nat → K) (t : K) (ht : t ≠ 0) (rs : List Round)
    (h : fixed w t rs) (bits : indices rs = 20) (all : axes rs = 22) :
    312 ≤ bytes false rs 8 ∧ 328 ≤ bytes true rs 8 ∧
    ArityBound.available < bytes false rs 8 ∧ ArityBound.available < bytes true rs 8 := by
  have hv := measured w t ht rs h
  obtain ⟨_,a,_,_,b⟩ := physical rs hv bits
  obtain ⟨_,c,_,_,d⟩ := stack rs hv bits all
  exact ⟨a,c,b,d⟩

end Gap.FactorCost
#print axioms Gap.FactorCost.crossing
#print axioms Gap.FactorCost.measured
#print axioms Gap.FactorCost.fixed_bytes
