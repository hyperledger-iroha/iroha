import Roots

/-!
A prefix may determine all coefficients and the acceptance rule, before
both fresh draws. Lists count draws before any rejection or extra guards.
The result assumes verification of the committed evaluations.
-/
namespace Gap.PrefixCount
open Lean.Grind

variable {E A : Type}

structure Instance (E : Type) where
  p : Nat → E
  x : Nat → E
  q : Nat → E
  w : Nat → E
  a : Polynomial E
  b : Polynomial E
  y : E

/-- Enumerate accepted pairs, grouping by the first coordinate. -/
def kept (s : List E) (accept : E → E → Bool) :=
  pairs (s.filter fun u => s.any (accept u)) (fun u => s.filter (accept u))

theorem allPairs (s : List E) (accept : E → E → Bool) :
    (kept s accept).length ≤ s.length * s.length := by
  unfold kept
  exact Nat.le_trans (pair_count (d := s.length) (fun _ _ => List.length_filter_le _ _))
    (Nat.mul_le_mul_right _ (List.length_filter_le _ _))

def charge (n : Nat) := 2*(n+3) * (2*(n+3)-1)

/-- Charge all possible pairs on outer errors and at most c elsewhere. -/
theorem partition (prefixes : List A) (bad : A → Bool) (cost : A → Nat) (q c : Nat)
    (all : ∀ t ∈ prefixes, cost t ≤ q * q)
    (good : ∀ t ∈ prefixes, bad t = false → cost t ≤ c) :
    (prefixes.map cost).sum ≤ prefixes.countP bad * q * q + prefixes.length * c := by
  induction prefixes with
  | nil => simp
  | cons t ts ih =>
    have h := ih (fun a ha => all a (List.mem_cons_of_mem _ ha))
      (fun a ha => good a (List.mem_cons_of_mem _ ha))
    rw [List.map_cons, List.sum_cons, List.length_cons, Nat.succ_mul, List.countP_cons]
    cases hb : bad t with
    | false =>
      have h₂ := good t (by simp) hb
      simp only [Bool.false_eq_true, if_false, Nat.add_zero]
      omega
    | true =>
      have h₁ := all t (by simp)
      simp only [if_true, Nat.succ_mul, Nat.add_mul]
      omega

variable [Field E]

/-- The joint linear query checked privately by the dense Rust audit. -/
def joint (i : Instance E) (n : Nat) (z : E) :=
  ev (weights i.w n) z * ev (padded i.p i.x i.q n) z -
    ev i.a z - z * z^(n+3) * ev i.b z = i.y * z^(n+3)

theorem joint_iff (i : Instance E) (n : Nat) (z : E) :
    joint i n z ↔ passes i.p i.x i.q i.w n i.a i.b i.y z := by
  unfold joint passes
  rw [Semiring.pow_succ]
  constructor <;> intro h <;> grind

/-- Every retained pair off the outer error set checks the same fixed
    incorrect instance at two distinct points. -/
def Checks (s : List E) (n : Nat) (i : Instance E) (accept : E → E → Bool) :=
  below i.a (n+3) ∧ below i.b (n+3) ∧ i.y ≠ dot i.x i.w n ∧
  ∀ u ∈ s, ∀ v ∈ s, accept u v = true →
    u ≠ v ∧ joint i n u ∧ joint i n v

theorem onePrefix (s : List E) (n : Nat) (i : Instance E) (accept : E → E → Bool)
    (nd : s.Nodup) (h : Checks s n i accept) : (kept s accept).length ≤ charge n := by
  obtain ⟨ha,hb,hy,checks⟩ := h
  unfold kept charge
  apply wrong_two_tests i.p i.x i.q i.w n i.a i.b i.y ha hb hy
  · exact nd.sublist List.filter_sublist
  · intro u hu
    obtain ⟨hu',hex⟩ := List.mem_filter.mp hu
    obtain ⟨v,hv,h⟩ := List.any_eq_true.mp hex
    exact (joint_iff i n u).mp (checks u hu' v hv h).2.1
  · intro u hu
    have hu' := (List.mem_filter.mp hu).1
    refine ⟨?_,nd.sublist List.filter_sublist,?_⟩
    · intro h
      exact (checks u hu' u hu' (List.mem_filter.mp h).2).1 rfl
    · intro v hv
      obtain ⟨hv',h⟩ := List.mem_filter.mp hv
      exact (joint_iff i n v).mp (checks u hu' v hv' h).2.2

/-- For Q = s.length, out of prefixes.length * Q² ordered trials,
    count at most prefixes.length * (D * Q + d * (d − 1)), d = 2(n+3). -/
theorem compose (prefixes : List A) (bad : A → Bool) (s : List E) (n D : Nat)
    (fixed : A → Instance E) (accept : A → E → E → Bool)
    (nd : s.Nodup) (outer : prefixes.countP bad * s.length ≤ D * prefixes.length)
    (checked : ∀ t ∈ prefixes, bad t = false → Checks s n (fixed t) (accept t)) :
    (prefixes.map fun t => (kept s (accept t)).length).sum ≤
      prefixes.length * (D * s.length + charge n) := by
  apply Nat.le_trans (partition prefixes bad _ s.length (charge n)
    (fun t _ => allPairs s (accept t))
    (fun t ht h => onePrefix s n (fixed t) (accept t) nd (checked t ht h)))
  rw [Nat.mul_add, ← Nat.mul_assoc prefixes.length D s.length, Nat.mul_comm prefixes.length D]
  exact Nat.add_le_add_right (Nat.mul_le_mul_right _ outer) _

theorem atWalletSize : charge (2^20) = 2097158 * 2097157 ∧
    charge (2^20) < 0xffffffff00000001^2 := by decide +kernel

/-- Round the additive charge up by one unit of 1/Q at the wallet size. -/
theorem wallet (prefixes : List A) (bad : A → Bool) (s : List E) (D : Nat)
    (fixed : A → Instance E) (accept : A → E → E → Bool)
    (nd : s.Nodup) (size : s.length = 0xffffffff00000001^2)
    (outer : prefixes.countP bad * s.length ≤ D * prefixes.length)
    (checked : ∀ t ∈ prefixes, bad t = false → Checks s (2^20) (fixed t) (accept t)) :
    (prefixes.map fun t => (kept s (accept t)).length).sum ≤
      prefixes.length * ((D+1) * s.length) := by
  apply Nat.le_trans (compose prefixes bad s _ D fixed accept nd outer checked)
  apply Nat.mul_le_mul_left
  rw [Nat.succ_mul]
  apply Nat.add_le_add_left
  rw [size]
  exact Nat.le_of_lt atWalletSize.2

#print axioms joint_iff
#print axioms compose
#print axioms wallet
#print axioms atWalletSize
end Gap.PrefixCount
