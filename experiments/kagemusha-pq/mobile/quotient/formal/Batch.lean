import Shifted

/-!
Fixed field elements f, a, b give at most N accepted mask pairs in an N by N
grid under f + α a + β b = 0, unless f = a = b = 0. Each triple is grouped
by its evaluation point and then by α. A second independent draw may have
additional restrictions.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

omit [Field E] in
theorem singleton_bound {xs : List E} (hn : xs.Nodup)
    (h : ∀ x ∈ xs, ∀ y ∈ xs, x = y) : xs.length ≤ 1 := by
  cases xs with
  | nil => exact Nat.zero_le 1
  | cons x xs =>
    cases xs with
    | nil => exact Nat.le_refl 1
    | cons y ys =>
      have := h x (by simp) y (by simp)
      subst y
      exact False.elim ((List.nodup_cons.mp hn).1 (by simp))

theorem scalar_unique {a x y : E} (ha : a ≠ 0) (h : x*a = y*a) : x = y := by
  have := cancel_product ha (show a*(x-y) = 0 by grind)
  grind

theorem sparse_plane {f a b : E} (h : f ≠ 0 ∨ a ≠ 0 ∨ b ≠ 0)
    (xs : List E) (ys : E → List E) (N : Nat) (hn : xs.Nodup) (hl : xs.length ≤ N)
    (hy : ∀ x ∈ xs, (ys x).Nodup ∧ (ys x).length ≤ N ∧ ys x ≠ [] ∧
      ∀ y ∈ ys x, f+x*a+y*b=0) :
    (pairs xs ys).length ≤ N := by
  by_cases hb : b = 0
  · have hs : xs.length ≤ 1 := by
      apply singleton_bound hn
      intro x hx x' hx'
      obtain ⟨y,hy'⟩ := List.exists_mem_of_ne_nil _ (hy x hx).2.2.1
      obtain ⟨y',hy''⟩ := List.exists_mem_of_ne_nil _ (hy x' hx').2.2.1
      have h1 := (hy x hx).2.2.2 y hy'
      have h2 := (hy x' hx').2.2.2 y' hy''
      have ha : a ≠ 0 := by grind
      exact scalar_unique ha (by grind)
    have hp := pair_count (d := N) (xs := xs) (ys := ys) (fun x hx => (hy x hx).2.1)
    exact Nat.le_trans hp (by simpa using Nat.mul_le_mul_right N hs)
  · have hs : ∀ x ∈ xs, (ys x).length ≤ 1 := by
      intro x hx
      obtain ⟨hd,_,_,he⟩ := hy x hx
      apply singleton_bound hd
      intro y h1 y' h2
      have := he y h1
      have := he y' h2
      exact scalar_unique hb (by grind)
    exact Nat.le_trans (pair_count hs) (by simpa using hl)

def rows (s : List E) (accept : E → E → Bool) := s.filter fun a => s.any (accept a)

def grid (s : List E) (accept : E → E → Bool) :=
  pairs (rows s accept) (fun a => s.filter (accept a))

omit [Field E] in
theorem grid_bound (s : List E) (p : E → E → Bool) :
    (grid s p).length ≤ s.length * s.length := by
  unfold grid rows
  exact Nat.le_trans (pair_count (d := s.length) (fun _ _ => List.length_filter_le _ _))
    (Nat.mul_le_mul_right _ (List.length_filter_le _ _))

theorem grid_sparse {f a b : E} (h : f ≠ 0 ∨ a ≠ 0 ∨ b ≠ 0) (s : List E)
    (hn : s.Nodup) (p : E → E → Bool)
    (hp : ∀ x ∈ s, ∀ y ∈ s, p x y = true → f+x*a+y*b=0) :
    (grid s p).length ≤ s.length := by
  unfold grid rows
  apply sparse_plane h _ _ s.length (hn.sublist List.filter_sublist) (List.length_filter_le _ _)
  intro x hx
  obtain ⟨h1,h2⟩ := List.mem_filter.mp hx
  obtain ⟨y,hy,ha⟩ := List.any_eq_true.mp h2
  refine ⟨hn.sublist List.filter_sublist,List.length_filter_le _ _,?_,?_⟩
  · have : y ∈ s.filter (p x) := List.mem_filter.mpr ⟨hy,ha⟩
    exact List.ne_nil_of_mem this
  · intro v hv
    obtain ⟨hv',hv''⟩ := List.mem_filter.mp hv
    exact hp x h1 v hv' hv''

/-- A triple is stored in the order (t,α,β). -/
def kept (s : List E) (accept : E → E → E → Bool) :=
  s.flatMap fun t => (grid s (accept t)).map fun ab => (t,ab)

omit [Field E] in
theorem sum_bounds (s : List E) (cost : E → Nat) (bad : E → Bool) (N : Nat)
    (h : ∀ t ∈ s, cost t ≤ N*N) (good : ∀ t ∈ s, bad t = false → cost t ≤ N) :
    (s.map cost).sum ≤ (s.filter bad).length * (N*N) + s.length*N := by
  induction s with
  | nil => simp
  | cons t ts ih =>
    have ht := ih (fun x hx => h x (List.mem_cons_of_mem _ hx))
      (fun x hx => good x (List.mem_cons_of_mem _ hx))
    rw [List.map_cons,List.sum_cons,List.length_cons,Nat.succ_mul]
    cases hb : bad t with
    | false =>
      have := good t (by simp) hb
      simp only [List.filter_cons,hb,Bool.false_eq_true,if_false]
      omega
    | true =>
      have := h t (by simp)
      simp only [List.filter_cons,hb,if_true,List.length_cons,Nat.succ_mul]
      omega

theorem batch_count [DecidableEq E] (s : List E) (hn : s.Nodup)
    (accept : E → E → E → Bool) (f a b : Polynomial E)
    (h : ∀ t ∈ s, ∀ x ∈ s, ∀ y ∈ s, accept t x y = true →
      ev f t + x*ev a t + y*ev b t = 0)
    (p : Polynomial E) (hmem : p = f ∨ p = a ∨ p = b)
    (d : Nat) (hd : bounded p (d+1)) (hz : ∃ j, coeff p j ≠ 0) :
    (kept s accept).length ≤ (d+1)*(s.length*s.length) := by
  let bad := fun t => decide (ev p t = 0)
  let cost := fun t => (grid s (accept t)).length
  have len : (kept s accept).length = (s.map cost).sum := by
    unfold kept cost
    rw [List.length_flatMap]
    simp only [List.length_map]
  have hb : (s.filter bad).length ≤ d := by
    obtain ⟨j,hj⟩ := hz
    have eq := canonical hd
    apply roots_bound (below_words (coeff p) (d+1)) (j := j) _
      (hn.sublist List.filter_sublist)
    · intro t ht
      have hr : ev p t = 0 := of_decide_eq_true (List.mem_filter.mp ht).2
      exact Eq.trans (same_eval eq t).symm hr
    · exact fun he => hj (Eq.trans (eq j) he)
  have hg : ∀ t ∈ s, bad t = false → cost t ≤ s.length := by
    intro t ht hbad
    have hp : ev p t ≠ 0 := of_decide_eq_false hbad
    apply grid_sparse (f := ev f t) (a := ev a t) (b := ev b t) _ s hn _ (h t ht)
    rcases hmem with rfl|rfl|rfl <;> simp [hp]
  rw [len,Nat.succ_mul]
  exact Nat.le_trans (sum_bounds s cost bad s.length (fun _ _ => grid_bound _ _) hg)
    (Nat.add_le_add_right (Nat.mul_le_mul_right _ hb) _)

end Gap.Auth
