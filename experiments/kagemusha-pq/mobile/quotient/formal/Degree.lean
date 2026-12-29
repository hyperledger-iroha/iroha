import Roots

/-!
Formal degree bounds look at coefficients after collecting repeated powers.
They are equivalent to a bounded canonical representative. Pointwise equality
alone is never used to infer equality of formal polynomials.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

def same (p q : Polynomial E) := ∀ j, coeff p j = coeff q j

def bounded (p : Polynomial E) (d : Nat) := ∀ j, d ≤ j → coeff p j = 0

theorem degree_of_below {p : Polynomial E} {d : Nat} (h : below p d) : bounded p d :=
  fun _ hj => coeff_absent (below_mono h hj)

theorem below_neg {p : Polynomial E} {d : Nat} (h : below p d) : below (neg p) d := by
  intro t ht
  obtain ⟨u,hu,rfl⟩ := List.mem_map.mp ht
  exact h u hu

omit [Field E] in
theorem has_bound (p : Polynomial E) : ∃ d, below p d := by
  induction p with
  | nil => exact ⟨0,by simp [below]⟩
  | cons u p ih =>
    obtain ⟨d,hd⟩ := ih
    refine ⟨d+u.1+1,?_⟩
    intro t ht
    rcases List.mem_cons.mp ht with rfl|h
    · omega
    · have := hd t h
      omega

theorem at_zero (p : Polynomial E) : ev p 0 = coeff p 0 := by
  induction p with
  | nil => rfl
  | cons t p ih =>
    rw [ev,ih,coeff]
    cases ht : t.1 with
    | zero => rw [if_pos rfl,Semiring.pow_zero]; grind
    | succ k => rw [if_neg (by omega),Semiring.pow_succ]; grind

theorem zero_eval {p : Polynomial E} {d : Nat} (h : below p d)
    (hz : ∀ j, coeff p j = 0) (z : E) : ev p z = 0 := by
  induction d generalizing p with
  | zero =>
    cases p with
    | nil => rfl
    | cons t ts =>
      have := h t (by simp)
      omega
  | succ d ih =>
    have hh : ∀ j, coeff (divided p 0) j = 0 := by
      intro j
      have ht := divided_coeff p 0 (j+1)
      rw [hz,if_neg (Nat.succ_ne_zero _),Nat.add_sub_cancel] at ht
      grind
    have ht := divided_ev p 0 z
    rw [at_zero,hz,ih (below_divided 0 h) hh] at ht
    grind

theorem same_eval {p q : Polynomial E} (h : same p q) (z : E) : ev p z = ev q z := by
  obtain ⟨d,hd⟩ := has_bound (p ++ neg q)
  have hz : ∀ j, coeff (p ++ neg q) j = 0 := by
    intro j
    rw [coeff_append,coeff_neg,h]
    grind
  have := zero_eval hd hz z
  rw [ev_append,ev_neg] at this
  grind

theorem coeff_words (x : Nat → E) (n j : Nat) :
    coeff (words x n) j = if j<n then x j else 0 := by
  induction n with
  | zero => simp [words,coeff]
  | succ n ih =>
    rw [words,coeff,ih]
    by_cases h : n=j
    · subst n
      rw [if_pos rfl,if_neg (by omega),if_pos (by omega)]
      grind
    · rw [if_neg h]
      split <;> split <;> first | omega | grind

def canon (p : Polynomial E) (d : Nat) := words (coeff p) d

theorem canonical {p : Polynomial E} {d : Nat} (h : bounded p d) : same p (canon p d) := by
  intro j
  unfold canon
  rw [coeff_words]
  split
  · rfl
  · exact h j (by omega)

theorem reduce_bound {p q : Polynomial E} {d : Nat} (h : same p q) (hb : below q d) :
    bounded p d := by
  intro j hj
  rw [h]
  exact degree_of_below hb j hj

theorem coeff_shift_add (s : Nat) (p : Polynomial E) (j : Nat) :
    coeff (shift s p) (s+j) = coeff p j := by
  induction p with
  | nil => rfl
  | cons t ts ih =>
    simp only [shift,List.map_cons,coeff,Nat.add_left_cancel_iff] at *
    rw [ih]

theorem shift_iff (s d : Nat) (p : Polynomial E) :
    bounded (shift s p) (s+d) ↔ bounded p d := by
  constructor
  · intro h j hj
    rw [←coeff_shift_add s p j]
    exact h (s+j) (by omega)
  · intro h j hj
    rw [show j=s+(j-s) by omega,coeff_shift_add]
    exact h (j-s) (by omega)

/-- A shift by five puts the two smaller sources and the two smaller
quotients on the same respective bounds as the largest ones. -/
theorem align (n : Nat) (p q : Polynomial E) :
    (bounded (shift 5 p) (n+8) ∧ bounded (shift 5 q) (n+6)) ↔
    (bounded p (n+3) ∧ bounded q (n+1)) := by
  rw [show n+8=5+(n+3) by omega,show n+6=5+(n+1) by omega,shift_iff,shift_iff]

end Gap.Auth
