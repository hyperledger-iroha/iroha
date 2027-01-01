import LowRank
import Image

/-!
A conditional algebraic bridge from one fixed early source to the
three masked cubics. In the powers-of-ρ combination the constant
coefficient is the pivot and each point contributes X then H, where
H is the strict high split before adding a pad. The source x can be
any K-valued vector, in particular a lifted base-field vector.

The same x, multilinear point, offsets, three sites and claimed packet
must be used for every ρ in the list. The theorem concerns a set of
distinct agreeing scalars. It does not authenticate x or the offsets,
model the challenge sampler, or assume that a verifier sees that list.
-/
namespace Gap.PackedImage
open Lean.Grind
open Common (Extension Row eval point)
open Image (Triple)

variable {E K : Type} [Field E] [Field K]

structure Seven (K : Type) where
  y : K
  u : K × K
  v : K × K
  t : K × K

def poly (s : Seven K) : Polynomial K :=
  [(0,s.y),(1,s.u.1),(2,s.u.2),(3,s.v.1),(4,s.v.2),(5,s.t.1),(6,s.t.2)]

private theorem determine (x y : Seven K) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, ev (poly x) ρ = ev (poly y) ρ) : x = y := by
  let p := poly x ++ neg (poly y)
  have bd : below p 7 := by simp [p,below,poly,neg]
  have h : ∀ ρ ∈ rs, ev p ρ = 0 := by
    intro ρ hr
    rw [ev_append,ev_neg,ok ρ hr]
    grind
  have eq (j : Nat) : coeff (poly x) j = coeff (poly y) j := by
    have z := vanish bd size nd h j
    rw [coeff_append,coeff_neg] at z
    grind
  have a := eq 0
  have b := eq 1
  have c := eq 2
  have d := eq 3
  have f := eq 4
  have g := eq 5
  have i := eq 6
  simp [poly,coeff] at a b c d f g i
  cases x
  cases y
  grind

/-- The offsets are fixed cubics before batching. -/
structure Data (E : Type) where
  u : E
  v : E
  a : E
  b : E
  k : Nat
  r : Nat → E
  dx : Row E
  dv : Row E

variable (e : Extension E K) (d : Data E)

def sites (p : K → Prop) :=
  p (e.up d.u) ∧ p (e.up d.v) ∧ p (point e d.a d.b)

def r (i : Nat) : K := e.up (d.r i)

def free (x : Nat → K) (z : K) : K × K :=
  let n := 2^d.k
  (ev (words x n) z,ev (high (Direct.body x (chi (r e d) d.k) n) n) z)

def original (x : Nat → K) : Seven K :=
  ⟨mle (r e d) d.k x,free e d x (e.up d.u),free e d x (e.up d.v),
    free e d x (point e d.a d.b)⟩

def unmask (p : Triple E) (z : K) : K × K :=
  (eval e p.x z - eval e d.dx z,eval e p.v z - eval e d.dv z)

def claimed (y : E) (p : Triple E) : Seven K :=
  ⟨e.up y,unmask e d p (e.up d.u),unmask e d p (e.up d.v),
    unmask e d p (point e d.a d.b)⟩

/-- A single instance of the four-outer-product kernel of
    LowRank.rank_four. All three sites use the same physical x. -/
def packed (x : Nat → K) (ρ : K) :=
  dot x (LowRank.kernel (chi (r e d) d.k) 1
    ⟨e.up d.u,ρ,ρ^(2:Nat)⟩ ⟨e.up d.v,ρ^(3:Nat),ρ^(4:Nat)⟩
    ⟨point e d.a d.b,ρ^(5:Nat),ρ^(6:Nat)⟩) (2^d.k)

theorem expansion (x : Nat → K) (ρ : K) :
    packed e d x ρ = ev (poly (original e d x)) ρ := by
  unfold packed
  rw [LowRank.packing]
  simp only [LowRank.value,poly,original,free,ev,Semiring.pow_zero,Semiring.pow_one]
  grind

def agrees (x : Nat → K) (y : E) (p : Triple E) (ρ : K) :=
  packed e d x ρ = ev (poly (claimed e d y p)) ρ

/-- Seven distinct successes force the pivot and both free claims
    at each of the three points. This needs no division by ρ. -/
theorem six (x : Nat → K) (y : E) (p : Triple E) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, agrees e d x y p ρ) :
    e.up y = mle (r e d) d.k x ∧ sites e d (fun z => unmask e d p z = free e d x z) := by
  have eq : claimed e d y p = original e d x := by
    apply determine _ _ rs size nd
    intro ρ hr
    rw [← expansion]
    exact (ok ρ hr).symm
  exact ⟨congrArg Seven.y eq,congrArg Seven.u eq,congrArg Seven.v eq,congrArg Seven.t eq⟩

def query (y : E) := Image.query e d.u d.v d.a d.b y d.r d.k

private theorem weight (z : K) (k : Nat) :
    Image.weight e d.r z k = sparse (r e d) z k := by
  induction k with
  | zero => rfl
  | succ k ih =>
    rw [Image.weight,sparse,ih]
    simp only [r]
    grind

def scale (z : K) := z * ev (weights (chi (r e d) d.k) (2^d.k)) z

private theorem factors (y : E) :
    sites e d (fun z =>
      eval e (query e d y).scale z = scale e d z ∧
      eval e (query e d y).step z = z^(2^d.k+1 : Nat)) := by
  have h := Image.weights e d.u d.v d.a d.b y d.r d.k
  simp only [scale,sparse_eq,← weight]
  exact h

/-- The right-hand sides depend on x and the fixed offsets only.
    The low value comes from the actual low split of T X G. -/
def matchesAt (x : Nat → K) (p : Triple E) (z : K) :=
  let n := 2^d.k
  let body := Direct.body x (chi (r e d) d.k) n
  eval e p.x z = ev (words x n) z + eval e d.dx z ∧
  eval e p.v z = ev (high body n) z + eval e d.dv z ∧
  eval e p.u z = ev (low body n) z + scale e d z * eval e d.dx z -
    z^(n+1) * eval e d.dv z

private theorem consequent (x : Nat → K) (y : E) (p : Triple E) (z : K)
    (pivot : e.up y = mle (r e d) d.k x)
    (given : unmask e d p z = free e d x z)
    (pair : eval e (query e d y).scale z = scale e d z ∧
      eval e (query e d y).step z = z^(2^d.k+1 : Nat))
    (check : Image.publicAt e (query e d y) p z) :
    matchesAt e d x p z := by
  let n := 2^d.k
  let w := chi (r e d) d.k
  have eq : ev (low (Direct.body x w n) n) z =
      scale e d z * ev (words x n) z - z^n * e.up y - z^(n+1)*ev (high (Direct.body x w n) n) z := by
    rw [LowRank.recover_low,LowRank.high_eval,pivot]
    unfold w n
    rw [mle_eq]
    rfl
  change eval e (query e d y).scale z * eval e p.x z - eval e p.u z -
    eval e (query e d y).step z * eval e p.v z = z^n * e.up y at check
  rw [pair.1,pair.2] at check
  simp only [unmask,free,Prod.mk.injEq] at given
  dsimp only [n,w] at eq check
  dsimp only [matchesAt]
  rw [eq]
  grind

def exactAtAll (x : Nat → K) (y : E) (p : Triple E) :=
  e.up y = mle (r e d) d.k x ∧ sites e d (matchesAt e d x p)

/-- The public equations force the three remaining evaluations. -/
theorem bridge (x : Nat → K) (y : E) (p : Triple E) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, agrees e d x y p ρ)
    (check : Image.check e (query e d y) p) :
    exactAtAll e d x y p := by
  obtain ⟨pivot,h₁,h₂,h₃⟩ := six e d x y p rs size nd ok
  obtain ⟨f₁,f₂,f₃⟩ := factors e d y
  have atOne := consequent e d x y p
  exact ⟨pivot,atOne _ pivot h₁ f₁ check.1,atOne _ pivot h₂ f₂ check.2.1,
    atOne _ pivot h₃ f₃ check.2.2⟩

theorem at_most_six (x : Nat → K) (y : E) (p : Triple E) (rs : List K)
    (nd : rs.Nodup) (ok : ∀ ρ ∈ rs, agrees e d x y p ρ)
    (check : Image.check e (query e d y) p)
    (different : ¬exactAtAll e d x y p) : rs.length ≤ 6 :=
  Nat.le_of_not_lt (fun h => different (bridge e d x y p rs h nd ok check))

private theorem unique_row (diff : d.u ≠ d.v) (outside : d.b ≠ 0) (p q : Row E)
    (h : sites e d (fun z => eval e p z = eval e q z)) : p = q := by
  let row := [q.1.1,q.1.2,q.2.1,q.2.2]
  have same (z : K) : eval e q z = Common.readRow e row z := by
    simp only [row,Common.read_cons,eval]
    have empty : Common.readRow e [] z = 0 := rfl
    rw [empty]
    grind
  have reduce := Common.unique e d.u d.v d.a d.b diff outside row
  exact (reduce p (h.1.trans (same _)) (h.2.1.trans (same _)) (h.2.2.trans (same _))).trans
    (reduce q (same _) (same _) (same _)).symm

/-- Equality of all twelve coefficients, relative to any triple with
    the prescribed masked evaluations on the same original vector. -/
theorem coefficients (diff : d.u ≠ d.v) (outside : d.b ≠ 0)
    (x : Nat → K) (y : E) (p q : Triple E) (rs : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, agrees e d x y p ρ)
    (check : Image.check e (query e d y) p)
    (reference : sites e d (matchesAt e d x q)) :
    e.up y = mle (r e d) d.k x ∧ p = q := by
  obtain ⟨pivot,h₁,h₂,h₃⟩ := bridge e d x y p rs size nd ok check
  obtain ⟨r₁,r₂,r₃⟩ := reference
  have hx := unique_row e d diff outside p.x q.x
    ⟨h₁.1.trans r₁.1.symm,h₂.1.trans r₂.1.symm,h₃.1.trans r₃.1.symm⟩
  have hv := unique_row e d diff outside p.v q.v
    ⟨h₁.2.1.trans r₁.2.1.symm,h₂.2.1.trans r₂.2.1.symm,h₃.2.1.trans r₃.2.1.symm⟩
  have hu := unique_row e d diff outside p.u q.u
    ⟨h₁.2.2.trans r₁.2.2.symm,h₂.2.2.trans r₂.2.2.symm,h₃.2.2.trans r₃.2.2.symm⟩
  refine ⟨pivot,?_⟩
  cases p
  cases q
  congr

/-- Checking all free values individually implies agreement for every
    scalar. This implication uses no challenge distribution. -/
theorem individual (x : Nat → K) (y : E) (p : Triple E)
    (pivot : e.up y = mle (r e d) d.k x)
    (checks : sites e d (fun z => unmask e d p z = free e d x z))
    (ρ : K) : agrees e d x y p ρ := by
  have h : claimed e d y p = original e d x := by
    unfold claimed original
    rw [pivot,checks.1,checks.2.1,checks.2.2]
  rw [agrees,h,expansion]

/-- For the same early x and fixed query data, there is at most one
    pivot and packet agreeing at more than six distinct scalars, even
    if the two candidate scalar sets are disjoint. -/
theorem unique (diff : d.u ≠ d.v) (outside : d.b ≠ 0)
    (x : Nat → K) (y y' : E) (p q : Triple E) (rs ss : List K)
    (size : 6 < rs.length) (nd : rs.Nodup)
    (ok : ∀ ρ ∈ rs, agrees e d x y p ρ)
    (check : Image.check e (query e d y) p)
    (size' : 6 < ss.length) (nd' : ss.Nodup)
    (ok' : ∀ ρ ∈ ss, agrees e d x y' q ρ)
    (check' : Image.check e (query e d y') q) : y = y' ∧ p = q := by
  have other := bridge e d x y' q ss size' nd' ok' check'
  have h := coefficients e d diff outside x y p q rs size nd ok check other.2
  exact ⟨e.inject (h.1.trans other.1.symm),h.2⟩

end Gap.PackedImage

#print axioms Gap.PackedImage.expansion
#print axioms Gap.PackedImage.six
#print axioms Gap.PackedImage.bridge
#print axioms Gap.PackedImage.at_most_six
#print axioms Gap.PackedImage.coefficients
#print axioms Gap.PackedImage.individual
#print axioms Gap.PackedImage.unique
