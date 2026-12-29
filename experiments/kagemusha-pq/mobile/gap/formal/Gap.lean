import Std

/-!
Finite sums of monomials over an arbitrary field. A list can contain repeated
exponents. The coefficient at a given exponent adds all matching terms.
No commitment or sampling assumption enters these identities.
-/
namespace Gap
open Lean.Grind
variable {E : Type} [Field E]

abbrev Polynomial (E : Type) := List (Nat × E)

def coeff (p : Polynomial E) (j : Nat) : E :=
  match p with
  | [] => 0
  | t :: ts => (if t.1 = j then t.2 else 0) + coeff ts j

def ev (p : Polynomial E) (z : E) : E :=
  match p with
  | [] => 0
  | t :: ts => t.2 * z^t.1 + ev ts z

def below (p : Polynomial E) (d : Nat) := ∀ t ∈ p, t.1 < d

def shift (s : Nat) (p : Polynomial E) : Polynomial E :=
  p.map fun t => (s + t.1, t.2)

def row (a : Nat × E) (p : Polynomial E) : Polynomial E :=
  p.map fun t => (a.1 + t.1, a.2 * t.2)

def product (p q : Polynomial E) : Polynomial E := p.flatMap fun a => row a q

def neg (p : Polynomial E) : Polynomial E := p.map fun t => (t.1, -t.2)

omit [Field E] in
theorem below_append {p q : Polynomial E} {d : Nat} (hp : below p d) (hq : below q d) :
    below (p ++ q) d := by
  intro t ht
  exact (List.mem_append.mp ht).elim (hp t) (hq t)

omit [Field E] in
theorem below_mono {p : Polynomial E} {d e : Nat} (hp : below p d) (h : d ≤ e) :
    below p e := fun t ht => Nat.lt_of_lt_of_le (hp t ht) h

omit [Field E] in
theorem below_shift {p : Polynomial E} {d s e : Nat} (hp : below p d) (h : s + d ≤ e) :
    below (shift s p) e := by
  intro t ht
  obtain ⟨b,hb,rfl⟩ := List.mem_map.mp ht
  have := hp b hb
  dsimp
  omega

theorem below_product {p q : Polynomial E} {d e k : Nat} (hp : below p d) (hq : below q e)
    (h : d + e ≤ k + 1) : below (product p q) k := by
  intro t ht
  obtain ⟨a,ha,ht⟩ := List.mem_flatMap.mp ht
  obtain ⟨b,hb,rfl⟩ := List.mem_map.mp ht
  have := hp a ha
  have := hq b hb
  dsimp
  omega

theorem coeff_absent {p : Polynomial E} {j : Nat} (h : below p j) : coeff p j = 0 := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    have ha : a.1 < j := h a (by simp)
    have hp : below p j := fun t ht => h t (by simp [ht])
    rw [coeff,if_neg (Nat.ne_of_lt ha),ih hp]
    grind

theorem coeff_shift {p : Polynomial E} {s j : Nat} (h : j < s) :
    coeff (shift s p) j = 0 := by
  induction p with
  | nil => rfl
  | cons t p ih =>
    simp only [shift,List.map_cons,coeff] at *
    rw [if_neg (by omega),ih]
    grind

theorem coeff_append (p q : Polynomial E) (j : Nat) :
    coeff (p ++ q) j = coeff p j + coeff q j := by
  induction p with
  | nil => simp only [List.nil_append,coeff]; grind
  | cons t p ih => simp only [List.cons_append,coeff,ih]; grind

theorem coeff_neg (p : Polynomial E) (j : Nat) : coeff (neg p) j = -coeff p j := by
  induction p with
  | nil => simp only [neg,List.map_nil,coeff]; grind
  | cons t p ih =>
    simp only [neg,List.map_cons,coeff] at *
    rw [ih]
    split <;> grind

theorem ev_append (p q : Polynomial E) (z : E) :
    ev (p ++ q) z = ev p z + ev q z := by
  induction p with
  | nil => simp only [List.nil_append,ev]; grind
  | cons t p ih => simp only [List.cons_append,ev,ih]; grind

theorem ev_neg (p : Polynomial E) (z : E) : ev (neg p) z = -ev p z := by
  induction p with
  | nil => simp only [neg,List.map_nil,ev]; grind
  | cons t p ih => simp only [neg,List.map_cons,ev] at *; rw [ih]; grind

theorem ev_shift (s : Nat) (p : Polynomial E) (z : E) :
    ev (shift s p) z = z^s * ev p z := by
  induction p with
  | nil => simp only [shift,List.map_nil,ev]; grind
  | cons t p ih =>
    simp only [shift,List.map_cons,ev] at *
    rw [ih,Semiring.pow_add]
    grind

theorem ev_row (a : Nat × E) (p : Polynomial E) (z : E) :
    ev (row a p) z = a.2 * z^a.1 * ev p z := by
  induction p with
  | nil => simp only [row,List.map_nil,ev]; grind
  | cons t p ih =>
    simp only [row,List.map_cons,ev] at *
    rw [ih,Semiring.pow_add]
    grind

theorem ev_product (p q : Polynomial E) (z : E) :
    ev (product p q) z = ev p z * ev q z := by
  induction p with
  | nil => simp only [product,List.flatMap_nil,ev]; grind
  | cons t p ih =>
    simp only [product,List.flatMap_cons,ev] at *
    rw [ev_append,ev_row,ih]
    grind

theorem shift_product (s : Nat) (p q : Polynomial E) :
    product (shift s p) q = shift s (product p q) := by
  induction p with
  | nil => rfl
  | cons t p ih =>
    simp only [product,shift,List.map_cons,List.flatMap_cons,List.map_append] at *
    rw [ih]
    simp only [row,List.map_map,Function.comp_def,Nat.add_assoc]

/-- Coefficients are already lifted from the base field. -/
def words (x : Nat → E) : Nat → Polynomial E
  | 0 => []
  | k+1 => (k,x k) :: words x k

def reversePrefix (w : Nat → E) (n : Nat) : Nat → Polynomial E
  | 0 => []
  | k+1 => (n-1-k,w k) :: reversePrefix w n k

def weights (w : Nat → E) (n : Nat) := reversePrefix w n n

def dot (x w : Nat → E) : Nat → E
  | 0 => 0
  | k+1 => x k * w k + dot x w k

omit [Field E] in
theorem below_words (x : Nat → E) (n : Nat) : below (words x n) n := by
  induction n with
  | zero => simp [below,words]
  | succ k ih =>
    intro t ht
    rw [words,List.mem_cons] at ht
    rcases ht with rfl|h
    · exact Nat.lt_succ_self _
    · exact Nat.lt_succ_of_lt (ih t h)

omit [Field E] in
theorem below_weights (w : Nat → E) (n : Nat) : below (weights w n) n := by
  suffices ∀ k, k ≤ n → below (reversePrefix w n k) n from this n (Nat.le_refl _)
  intro k
  induction k with
  | zero => simp [below,reversePrefix]
  | succ k ih =>
    intro hk t ht
    rw [reversePrefix,List.mem_cons] at ht
    rcases ht with rfl|h
    · dsimp; omega
    · exact ih (by omega) t h

theorem diagonal (x w : Nat → E) (n i k : Nat) (hi : i < n) (hk : k ≤ n) :
    coeff (row (4+i,x i) (reversePrefix w n k)) (n+3) =
      if i < k then x i * w i else 0 := by
  induction k with
  | zero => simp [reversePrefix,row,coeff]
  | succ k ih =>
    rw [reversePrefix]
    simp only [row,List.map_cons,coeff] at *
    rw [ih (by omega)]
    by_cases h : i = k
    · subst i; rw [if_pos (by omega),if_neg (by omega),if_pos (by omega)]; grind
    · rw [if_neg (by omega)]
      split <;> split <;> first | omega | grind

theorem middle (x w : Nat → E) (n k : Nat) (hk : k ≤ n) :
    coeff (product (shift 4 (words x k)) (weights w n)) (n+3) = dot x w k := by
  induction k with
  | zero => rfl
  | succ k ih =>
    change coeff (row (4+k,x k) (reversePrefix w n n) ++
      product (shift 4 (words x k)) (weights w n)) (n+3) = _
    rw [coeff_append,diagonal x w n k n (by omega) (by omega),if_pos (by omega),
      ih (by omega),dot]

def padded (p x q : Nat → E) (n : Nat) : Polynomial E :=
  words p 4 ++ shift 4 (words x n) ++ shift (4+n) (words q 4)

def core (x w : Nat → E) (n : Nat) := product (shift 4 (words x n)) (weights w n)

def pad (p w : Nat → E) (n : Nat) := product (words p 4) (weights w n)

theorem below_pad (p w : Nat → E) (n : Nat) : below (pad p w n) (n+3) :=
  below_product (below_words p 4) (below_weights w n) (by omega)

theorem below_core (x w : Nat → E) (n : Nat) : below (core x w n) (2*(n+3)+1) :=
  below_product (below_shift (below_words x n) (Nat.le_refl (4+n))) (below_weights w n)
    (by omega)

theorem separate (p x q w : Nat → E) (n : Nat) :
    product (padded p x q n) (weights w n) =
      pad p w n ++ core x w n ++ shift (n+3+1) (pad q w n) := by
  unfold padded pad core
  have h (a b c : Polynomial E) :
      product (a ++ b) c = product a c ++ product b c := List.flatMap_append
  rw [h,h,shift_product (4+n),show 4+n=n+3+1 by omega]

theorem extracted (p x q w : Nat → E) (n : Nat) :
    coeff (product (padded p x q n) (weights w n)) (n+3) = dot x w n := by
  rw [separate,coeff_append,coeff_append,coeff_absent (below_pad p w n),
    coeff_shift (Nat.lt_succ_self (n+3))]
  unfold core
  rw [middle x w n n (Nat.le_refl n)]
  grind

theorem below_padded_product (p x q w : Nat → E) (n : Nat) :
    below (product (padded p x q n) (weights w n)) (2*(n+3)+1) := by
  rw [separate]
  exact below_append
    (below_append (below_mono (below_pad p w n) (by omega)) (below_core x w n))
    (below_shift (below_pad q w n) (by omega))

def low (s : Polynomial E) (m : Nat) : Polynomial E := s.filter (fun t => decide (t.1 < m))

def high (s : Polynomial E) (m : Nat) : Polynomial E :=
  (s.filter (fun t => decide (m < t.1))).map fun t => (t.1-(m+1),t.2)

omit [Field E] in
theorem below_low (s : Polynomial E) (m : Nat) : below (low s m) m := by
  intro t ht
  exact of_decide_eq_true (List.mem_filter.mp ht).2

omit [Field E] in
theorem below_high {s : Polynomial E} {m : Nat} (hs : below s (2*m+1)) :
    below (high s m) m := by
  intro t ht
  obtain ⟨a,ha,rfl⟩ := List.mem_map.mp ht
  have ha' := hs a (List.mem_filter.mp ha).1
  have ha'' : m < a.1 := of_decide_eq_true (List.mem_filter.mp ha).2
  dsimp
  omega

theorem split_eval (s : Polynomial E) (m : Nat) (z : E) :
    ev s z = ev (low s m) z + z^m * coeff s m + z^(m+1) * ev (high s m) z := by
  induction s with
  | nil => simp [low,high,ev,coeff]; grind
  | cons a s ih =>
    rcases Nat.lt_trichotomy a.1 m with h|h|h
    · have hn : ¬m<a.1 := by omega
      have he : a.1 ≠ m := by omega
      simp [low,high,ev,coeff,h,hn,he] at ih ⊢
      grind
    · simp [low,high,ev,coeff,h] at ih ⊢
      grind
    · have hn : ¬a.1<m := by omega
      have he : a.1 ≠ m := by omega
      have hz : z^a.1 = z^(m+1)*z^(a.1-(m+1)) := by
        rw [←Semiring.pow_add,show m+1+(a.1-(m+1))=a.1 by omega]
      simp [low,high,ev,coeff,h,hn,he] at ih ⊢
      rw [hz]
      grind

def leftPart (p x w : Nat → E) (n : Nat) := pad p w n ++ low (core x w n) (n+3)

def rightPart (q x w : Nat → E) (n : Nat) := pad q w n ++ high (core x w n) (n+3)

theorem correct (p x q w : Nat → E) (n : Nat) :
    below (leftPart p x w n) (n+3) ∧ below (rightPart q x w n) (n+3) ∧
    ∀ z, ev (padded p x q n) z * ev (weights w n) z =
      ev (leftPart p x w n) z + z^(n+3) * dot x w n +
        z^(n+3+1) * ev (rightPart q x w n) z := by
  refine ⟨below_append (below_pad p w n) (below_low _ _),
    below_append (below_pad q w n) (below_high (below_core x w n)), ?_⟩
  intro z
  have hc : coeff (core x w n) (n+3) = dot x w n := middle x w n n (Nat.le_refl n)
  unfold leftPart rightPart
  rw [←ev_product,separate,ev_append,ev_append,ev_shift,ev_append,ev_append,
    split_eval (core x w n) (n+3),hc]
  grind

def assemble (a b : Polynomial E) (m : Nat) (y : E) : Polynomial E :=
  a ++ [(m,y)] ++ shift (m+1) b

def residual (p x q w : Nat → E) (n : Nat) (a b : Polynomial E) (y : E) :=
  product (padded p x q n) (weights w n) ++ neg (assemble a b (n+3) y)

theorem eval_residual (p x q w : Nat → E) (n : Nat) (a b : Polynomial E) (y z : E) :
    ev (residual p x q w n a b y) z = ev (padded p x q n) z * ev (weights w n) z -
      (ev a z + z^(n+3)*y + z^(n+3+1)*ev b z) := by
  unfold residual assemble
  rw [ev_append,ev_product,ev_neg,ev_append,ev_append,ev_shift]
  simp only [ev]
  grind

theorem bad_claim (p x q w : Nat → E) (n : Nat) (a b : Polynomial E) (y : E)
    (ha : below a (n+3)) (hb : below b (n+3)) (hy : y ≠ dot x w n) :
    below (residual p x q w n a b y) (2*(n+3)+1) ∧
      coeff (residual p x q w n a b y) (n+3) ≠ 0 := by
  constructor
  · apply below_append (below_padded_product p x q w n)
    have h : below (assemble a b (n+3) y) (2*(n+3)+1) :=
      below_append (below_append (below_mono ha (by omega)) (by simp [below]; omega))
        (below_shift hb (by omega))
    intro t ht
    obtain ⟨u,hu,rfl⟩ := List.mem_map.mp ht
    exact h u hu
  · unfold residual assemble
    rw [coeff_append,extracted,coeff_neg,coeff_append,coeff_append,coeff_absent ha,
      coeff_shift (Nat.lt_succ_self (n+3))]
    simp only [coeff,if_true]
    grind

end Gap
