import Consequences
import Quadratic

/-! The fixed subfield of a given involution and a concrete coordinate split. -/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation mix unmix mix_unmix unmix_mix)
variable {E : Type u} [Field E]

def Base (s : Conjugation E) (p : Coeff E) := ∀ i, s.σ (p i) = p i

theorem one (s : Conjugation E) : s.σ 1 = 1 := by
  have a := s.times 1 (s.σ 1)
  have h := s.twice 1
  rw [show (1:E)*s.σ 1=s.σ 1 by grind, h] at a
  grind

theorem sub (s : Conjugation E) (x y : E) : s.σ (x-y) = s.σ x - s.σ y := by
  have h := s.plus (x-y) y
  rw [show x-y+y=x by grind] at h
  grind

theorem power (s : Conjugation E) (x : E) (n : Nat) : s.σ (x^n) = (s.σ x)^n := by
  induction n with
  | zero => rw [Semiring.pow_zero, Semiring.pow_zero, one]
  | succ n ih => rw [Semiring.pow_succ, Semiring.pow_succ, s.times, ih]

theorem base_div (s : Conjugation E) (x y : E) (a : s.σ x = x) (b : s.σ y = y)
    (ne : y ≠ 0) : s.σ (x/y) = x/y := by
  have cancel : x/y*y=x := by grind
  have h := s.times (x/y) y
  rw [cancel,a,b] at h
  grind

theorem conjugate_eval (s : Conjugation E) (n : Nat) (p : Coeff E) (x : E)
    (hp : Base s p) : s.σ (eval n p x) = eval n p (s.σ x) := by
  induction n with
  | zero => exact s.zero
  | succ n ih =>
    rw [eval, eval, s.plus, s.times, power, hp, ih]

theorem eval_mix (n : Nat) (p q r : Coeff E) (a b : E)
    (h : ∀ i, p i = a*q i+b*r i) (x : E) :
    eval n p x = a*eval n q x+b*eval n r x := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih, h n]; grind

theorem zero_pair (s : Conjugation E) (a b u v : E) (det : a*s.σ b-b*s.σ a ≠ 0)
    (h : a*u+b*v = 0) (k : s.σ a*u+s.σ b*v = 0) : u = 0 ∧ v = 0 := by
  have e : mix a b (s.σ a) (s.σ b) (u,v) = mix a b (s.σ a) (s.σ b) (0,0) := by
    apply Prod.ext <;> simp only [mix] <;> grind
  have l := congrArg (unmix a b (s.σ a) (s.σ b)) e
  rw [unmix_mix det, unmix_mix det] at l
  exact Prod.mk.inj l

/-- Coordinates of x in a,b, calculated in the extension field. -/
def split (s : Conjugation E) (a b x : E) : E × E :=
  unmix a b (s.σ a) (s.σ b) (x,s.σ x)

theorem split_spec (s : Conjugation E) (a b x : E) (det : a*s.σ b-b*s.σ a ≠ 0) :
    let c := split s a b x
    s.σ c.1 = c.1 ∧ s.σ c.2 = c.2 ∧ x = a*c.1 + b*c.2 := by
  let c := split s a b x
  have h : mix a b (s.σ a) (s.σ b) c = (x,s.σ x) := mix_unmix det _
  have l : a*c.1+b*c.2 = x := congrArg Prod.fst h
  have r : s.σ a*c.1+s.σ b*c.2 = s.σ x := congrArg Prod.snd h
  have l' := congrArg s.σ l
  have r' := congrArg s.σ r
  rw [s.plus, s.times, s.times] at l'
  rw [s.plus, s.times, s.times, s.twice, s.twice, s.twice] at r'
  have e : mix a b (s.σ a) (s.σ b) (s.σ c.1,s.σ c.2) = (x,s.σ x) := by
    exact Prod.ext r' l'
  rw [← h] at e
  have d := congrArg (unmix a b (s.σ a) (s.σ b)) e
  rw [unmix_mix det,unmix_mix det] at d
  exact ⟨congrArg Prod.fst d,congrArg Prod.snd d,l.symm⟩

structure Decomposition (s : Conjugation E) (a b : E) (p u v : Coeff E) : Prop where
  left : Base s u
  right : Base s v
  combined : ∀ i, p i = a*u i + b*v i

theorem decompose (s : Conjugation E) (a b : E) (p : Coeff E) (n : Nat)
    (det : a*s.σ b-b*s.σ a ≠ 0) (bound : Bound n p) :
    ∃ u v, Bound n u ∧ Bound n v ∧ Decomposition s a b p u v := by
  let u := fun i => (split s a b (p i)).1
  let v := fun i => (split s a b (p i)).2
  have z (i : Nat) (hi : n ≤ i) : split s a b (p i) = (0,0) := by
    rw [bound i hi,split,s.zero]
    apply Prod.ext <;> simp only [unmix] <;> grind
  have good (i : Nat) := split_spec s a b (p i) det
  exact ⟨u,v,fun i hi => congrArg Prod.fst (z i hi),fun i hi => congrArg Prod.snd (z i hi),
         ⟨fun i => (good i).1,fun i => (good i).2.1,fun i => (good i).2.2⟩⟩

theorem decompose_at_zeros (s : Conjugation E) (a b : E) (p u v : Coeff E)
    (det : a*s.σ b-b*s.σ a ≠ 0) (d : Decomposition s a b p u v) (n : Nat) (z : E)
    (h : eval n p z = 0) (k : eval n p (s.σ z) = 0) :
    eval n u z = 0 ∧ eval n v z = 0 := by
  rw [eval_mix n p u v a b d.combined] at h k
  have other := congrArg s.σ k
  rw [s.plus,s.times,s.times,conjugate_eval s _ _ _ d.left,
      conjugate_eval s _ _ _ d.right,s.twice,s.zero] at other
  exact zero_pair s a b _ _ det h other

end FourLane
