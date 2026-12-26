import Radix

/-!
Existence of the coset restriction is in Radix. Here uniqueness is proved
directly over any field, from the list of distinct sample points alone.
-/
namespace Coverage
open Lean.Grind
variable {F : Type u} [Field F]

theorem eval_add (n : Nat) (p q : Coeff F) (x : F) :
    eval n (fun i => p i + q i) x = eval n p x + eval n q x := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih]; grind

def pad (n : Nat) (p : Coeff F) : Coeff F := fun i => if i < n then p i else 0

theorem eval_pad (n : Nat) (p : Coeff F) (x : F) :
    eval (n+1) (pad n p) x = eval n p x := by
  have e : eval n (pad n p) x = eval n p x := by
    apply eval_congr
    intro k hk
    rw [pad, if_pos hk]
  rw [eval, e, pad, if_neg (by omega)]
  grind

/-- Removing a point leaves at most n coefficients. -/
theorem factor (n : Nat) (p : Coeff F) (a : F) :
    ∃ q : Coeff F, ∀ x, eval (n+1) p x - eval (n+1) p a = (x-a)*eval n q x := by
  induction n with
  | zero =>
    refine ⟨p, ?_⟩
    intro x
    simp only [eval, Semiring.pow_zero]
    grind
  | succ n ih =>
    obtain ⟨q,h⟩ := ih
    refine ⟨fun i => pad n q i + p (n+1)*powers (n+1) a i, ?_⟩
    intro x
    have h₁ := h x
    have h₂ := telescoping (n+1) a x
    unfold series at h₂
    rw [eval_add, eval_pad, eval_scale]
    conv => lhs; lhs; rw [eval]
    conv => lhs; rhs; rw [eval]
    grind

/-- A polynomial represented by fewer than one plus the number of
distinct samples is uniquely determined as an evaluation function. -/
theorem unique (nodes : List F) (p q : Coeff F) (distinct : nodes.Nodup)
    (agree : ∀ t, t ∈ nodes → eval nodes.length p t = eval nodes.length q t) (x : F) :
    eval nodes.length p x = eval nodes.length q x := by
  induction nodes generalizing p q with
  | nil => rfl
  | cons a rest ih =>
    have sep := List.nodup_cons.mp distinct
    simp only [List.length_cons] at agree ⊢
    have base := agree a (by simp)
    obtain ⟨u,hu⟩ := factor rest.length p a
    obtain ⟨v,hv⟩ := factor rest.length q a
    have e : ∀ t, t ∈ rest → eval rest.length u t = eval rest.length v t := by
      intro t ht
      have ne : t ≠ a := by
        intro h
        rw [h] at ht
        exact sep.1 ht
      have value := agree t (by simp [ht])
      have left := hu t
      have right := hv t
      grind
    have both := ih u v sep.2 e
    have left := hu x
    have right := hv x
    grind

/-- Any valid interpolant, in any sample order, gives the same beta
value as the fold. The premise is explicit about the distinct coset. -/
theorem interpolation (w m : Nat) (p q : Coeff F) (nodes : List F)
    (y beta : F) (count : nodes.length = w) (distinct : nodes.Nodup)
    (coset : ∀ x, x ∈ nodes → x^w = y)
    (agrees : ∀ x, x ∈ nodes → eval w q x = eval (w*m) p x) :
    eval w q beta = eval m (fold w beta p) y := by
  have h : ∀ x, x ∈ nodes → eval w q x = eval w (restriction w m p y) x := by
    intro x hx
    rw [agrees x hx, restriction_on_coset w m p y x (coset x hx)]
  rw [fold_restriction]
  subst w
  exact unique nodes _ _ distinct h beta

end Coverage
