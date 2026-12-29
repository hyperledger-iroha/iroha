import Batch

/-!
The reader's six linear weights and target. A fixed family with a common
authenticated width gives a count on the number of accepted triples and
pairs of triples for an invalid source, split, or point claim.
-/
namespace Gap.Auth
open Lean.Grind
variable {E : Type} [Field E]

namespace Claim
variable (c : Claim E)

def weighted (q : Polynomial E) (h : Nat) (u v t mix : E) :=
  mix*t^h * ev c.p t + (u-t)*(t-v)*mix * ev q t

def target (h : Nat) (u v t mix : E) :=
  mix*t^h * (c.a + (t-u)*(v-u)⁻¹*(c.b-c.a))

theorem as_weighted (q : Polynomial E) (h : Nat) (u v t mix : E) :
    mix * ev (c.residual h u v q) t = c.weighted q h u v t mix - c.target h u v t mix := by
  rw [residual_ev,slope,Field.div_eq_mul_inv,weighted,target]
  grind

theorem residual_bound (u v : E) (h L M : Nat) (q : Polynomial E)
    (hc : bounded c.p L) (hq : below q L)
    (hL : 2 ≤ L) (hm : h+L ≤ M) (hm' : L+2 ≤ M) :
    bounded (c.residual h u v q) M := by
  have h1 := (shift_iff h L (minus c.p (interpolant u v c.a c.b))).mpr
    ((minus_degree (below_mono (interp_bound u v c.a c.b) hL)).mpr hc)
  have h2 := (quadratic_degree L u v q).mpr (degree_of_below hq)
  intro j hj
  unfold residual left minus
  unfold minus at h1
  rw [coeff_append,coeff_neg,h1 j (by omega),h2 j (by omega)]
  grind

end Claim

/-- The triple order here is (t,α,β). -/
def kept_twice [DecidableEq E] (s : List E) (accept : E → E → E → Bool) :=
  let ok := kept s accept
  pairs ok fun first => ok.filter fun second => decide (first.1 ≠ second.1)

omit [Field E] in
theorem independent [DecidableEq E] (s : List E) (accept : E → E → E → Bool)
    (C : Nat) (h : (kept s accept).length ≤ C) : (kept_twice s accept).length ≤ C*C := by
  unfold kept_twice
  exact Nat.le_trans (pair_count (d := C) (fun _ _ =>
    Nat.le_trans (List.length_filter_le _ _) h)) (Nat.mul_le_mul_right C h)

/-- The all-six width, both source caps, and both shifts. -/
def width : Nat := 2^21
def sourceCap : Nat := 2^20+8
def splitCap : Nat := 2^20+3
def sourceH : Nat := 1048570
def splitH : Nat := 1048575
def top : Nat := 3145726

structure Family (E : Type) where
  f : Claim E
  a : Claim E
  b : Claim E
  qf : Polynomial E
  qa : Polynomial E
  qb : Polynomial E

namespace Family
variable (r : Family E)

def fixed :=
  bounded r.f.p width ∧ bounded r.a.p width ∧ bounded r.b.p width ∧
    below r.qf width ∧ below r.qa width ∧ below r.qb width

def valid (u v : E) :=
  r.f.valid sourceCap u v ∧ r.a.valid splitCap u v ∧ r.b.valid splitCap u v

def read (u v t x y : E) :=
  r.f.weighted r.qf sourceH u v t 1 + r.a.weighted r.qa splitH u v t x +
    r.b.weighted r.qb splitH u v t y =
  r.f.target sourceH u v t 1 + r.a.target splitH u v t x + r.b.target splitH u v t y

theorem read_iff (u v t x y : E) :
    r.read u v t x y ↔
      ev (r.f.residual sourceH u v r.qf) t + x * ev (r.a.residual splitH u v r.qa) t +
        y * ev (r.b.residual splitH u v r.qb) t = 0 := by
  have hf := r.f.as_weighted r.qf sourceH u v t 1
  rw [Claim.as_weighted,Claim.as_weighted,read]
  constructor <;> intro h <;> grind

theorem count_one [DecidableEq E] (s : List E) (hn : s.Nodup)
    (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v)
    (hf : r.fixed) (bad : ¬r.valid u v) (accept : E → E → E → Bool)
    (check : ∀ t ∈ s, ∀ x ∈ s, ∀ y ∈ s, accept t x y = true → r.read u v t x y) :
    (kept s accept).length ≤ (top+1)*(s.length*s.length) := by
  obtain ⟨hf,ha,hb,hqf,hqa,hqb⟩ := hf
  have he := fun t ht x hx y hy h =>
    (r.read_iff u v t x y).mp (check t ht x hx y hy h)
  by_cases hf' : r.f.valid sourceCap u v
  · by_cases ha' : r.a.valid splitCap u v
    · have hb' : ¬r.b.valid splitCap u v := fun h => bad ⟨hf',ha',h⟩
      have hz := r.b.bad splitCap splitH width (by decide) (by decide) u v hu hv huv _ hqb hb'
      exact batch_count s hn accept _ _ _ he _ (.inr (.inr rfl)) top
        (r.b.residual_bound u v splitH width _ _ hb hqb (by decide) (by decide) (by decide)) hz
    · have hz := r.a.bad splitCap splitH width (by decide) (by decide) u v hu hv huv _ hqa ha'
      exact batch_count s hn accept _ _ _ he _ (.inr (.inl rfl)) top
        (r.a.residual_bound u v splitH width _ _ ha hqa (by decide) (by decide) (by decide)) hz
  · have hz := r.f.bad sourceCap sourceH width (by decide) (by decide) u v hu hv huv _ hqf hf'
    exact batch_count s hn accept _ _ _ he _ (.inl rfl) top
      (r.f.residual_bound u v sourceH width _ _ hf hqf (by decide) (by decide) (by decide)) hz

theorem count_two [DecidableEq E] (s : List E) (hn : s.Nodup)
    (u v : E) (hu : u ≠ 0) (hv : v ≠ 0) (huv : u ≠ v)
    (hf : r.fixed) (bad : ¬r.valid u v) (accept : E → E → E → Bool)
    (check : ∀ t ∈ s, ∀ x ∈ s, ∀ y ∈ s, accept t x y = true → r.read u v t x y) :
    (kept_twice s accept).length ≤
      ((top+1)*(s.length*s.length))*((top+1)*(s.length*s.length)) :=
  independent s accept _ (r.count_one s hn u v hu hv huv hf bad accept check)

end Family
end Gap.Auth
