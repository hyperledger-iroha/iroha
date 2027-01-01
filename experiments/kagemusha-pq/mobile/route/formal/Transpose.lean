import Std

/-!
Local identities for a joint early and late query in the common evaluation
field. All quantities are arbitrary, already embedded field elements.
Here a = z G(z), c = z^(n+1) and rhs = z^n y in the intended application.
No step uses division, separation of the sites or a sampling hypothesis.

The three sites' consistency conditions are premises, not consequences of
one scalar equality. These identities say nothing about authentication,
hiding, the hash functions or correspondence with a particular implementation.
-/
namespace Gap.Transpose
open Lean.Grind
variable {K : Type} [Field K]

/-- The early channels have coefficients α, ρ α. The late channels
have coefficients σ α, ρ σ α. -/
def wx (σ α a : K) : K := α + σ * α * a
def wv (ρ σ α c : K) : K := α * ρ + σ * α * (ρ - c)
def wu (σ α : K) : K := σ * α
def wh (ρ σ α : K) : K := ρ * wu σ α

/-- Offset weights are the transpose of the two free translations
and the dependent translation a·dx − c·dv. -/
theorem offset_weights (ρ σ α a c dx dv : K) :
    wx σ α a * dx + wv ρ σ α c * dv =
      α * dx + (α * ρ) * dv + σ * (α * (a * dx - c * dv) + (α * ρ) * dv) := by
  unfold wx wv
  grind

/-- One base-field pair embedded as d + ω e. This is also the low
and high limb rule for each of the eight head coefficients. -/
theorem pair_weights (z ω w d e : K) (j : Nat) :
    (w * z^j) * d + (w * z^j * ω) * e = w * (z^j * (d + ω * e)) := by
  grind

structure Site (K : Type) where
  a : K
  c : K
  rhs : K
  /-- Early source and unpadded strict high part. -/
  x : K
  h : K
  /-- Late product with its private low and high pads. -/
  u : K
  v : K
  l : K
  r : K
  /-- Free translations from A. -/
  dx : K
  dv : K
  /-- Free translations from the public shift D. -/
  tx : K
  tv : K
  /-- The three public cubic evaluations. -/
  zx : K
  zu : K
  zv : K

namespace Site
variable (s : Site K)

def value (ρ σ α : K) : K :=
  α * s.x + (α * ρ) * s.h +
  wx σ α s.a * s.dx + wv ρ σ α s.c * s.dv +
  wu σ α * s.u + wh ρ σ α * s.v +
  (-wu σ α) * s.l + (-wh ρ σ α) * s.r

def target (ρ σ α : K) : K :=
  α * s.zx + (α * ρ) * s.zv + σ * α * (s.zu + ρ * s.zv) -
  (wx σ α s.a * s.tx + wv ρ σ α s.c * s.tv)

/-- Remove only the public translation. The arbitrary public pad
values L and R are restored to the last two cubics before evaluation. -/
def x' : K := s.zx - s.tx
def u' (L : K) : K := s.zu - s.a * s.tx + s.c * s.tv + L
def v' (R : K) : K := s.zv - s.tv + R

theorem correction (ρ σ α L R : K) :
    s.target ρ σ α =
      α * s.x' + α * ρ * (s.v' R - R) +
      σ * α * ((s.u' L - L) + ρ * (s.v' R - R)) := by
  unfold target wx wv x' u' v'
  grind

def earlyResidual (ρ α : K) : K :=
  α * (s.x + (s.dx + s.tx) - s.zx) +
  (α * ρ) * (s.h + (s.dv + s.tv) - s.zv)

def lateResidual (ρ α : K) : K :=
  α * (s.u - s.l + s.a * (s.dx + s.tx) - s.c * (s.dv + s.tv) - s.zu) +
  (α * ρ) * (s.v - s.r + (s.dv + s.tv) - s.zv)

/-- Equality of residuals, including when the supplied data disagree. -/
theorem transpose (ρ σ α : K) :
    s.value ρ σ α - s.target ρ σ α =
    s.earlyResidual ρ α + σ * s.lateResidual ρ α := by
  unfold value target earlyResidual lateResidual wx wv wh wu
  grind

def early : Prop :=
  s.zx = s.x + (s.dx + s.tx) ∧ s.zv = s.h + (s.dv + s.tv)

def late : Prop :=
  s.zu = s.u - s.l + s.a * (s.dx + s.tx) - s.c * (s.dv + s.tv) ∧
  s.zv = s.v - s.r + (s.dv + s.tv)

def image : Prop := s.a * s.zx - s.zu - s.c * s.zv = s.rhs

/-- Agreement of both unpadded late products with the early split. -/
def split : Prop :=
  s.v - s.r = s.h ∧ s.u - s.l = s.a * s.x - s.c * s.h - s.rhs

/-- The expected values of the three public cubics from the early split. -/
def cubics : Prop :=
  s.zx = s.x + (s.dx + s.tx) ∧
  s.zu = (s.a * s.x - s.c * s.h - s.rhs) +
    s.a * (s.dx + s.tx) - s.c * (s.dv + s.tv) ∧
  s.zv = s.h + (s.dv + s.tv)

theorem consistency : s.early ∧ s.late ∧ s.image ↔ s.split ∧ s.cubics := by
  unfold early late image split cubics
  grind

theorem agreement (e : s.early) (l : s.late) (ρ σ α : K) :
    s.value ρ σ α = s.target ρ σ α := by
  have h := s.transpose ρ σ α
  unfold earlyResidual lateResidual at h
  unfold early at e
  unfold late at l
  grind

end Site

/-- Three sites in the fixed order u, v, τ. -/
structure Sites (K : Type) where
  first : Site K
  second : Site K
  third : Site K

namespace Sites
variable (p : Sites K)

def sum (ρ : K) (f : Site K → K → K) : K :=
  f p.first ρ + f p.second (ρ^(3:Nat)) + f p.third (ρ^(5:Nat))

/-- Keep the middle coefficient on each side. This identity holds
for any supplied values m,y, with no assumption that m = y. -/
theorem joint (m y ρ σ : K) :
    (m + p.sum ρ (fun s => s.value ρ σ)) -
    (y + p.sum ρ (fun s => s.target ρ σ)) =
      (m - y) + p.sum ρ (fun s => s.earlyResidual ρ) +
      σ * p.sum ρ (fun s => s.lateResidual ρ) := by
  have a := p.first.transpose ρ σ ρ
  have b := p.second.transpose ρ σ (ρ^(3:Nat))
  have c := p.third.transpose ρ σ (ρ^(5:Nat))
  simp only [sum]
  grind

theorem corrected (ρ σ : K) (L R : Site K → K) :
    p.sum ρ (fun s => s.target ρ σ) =
      p.sum ρ (fun s α =>
        α * s.x' + α * ρ * (s.v' (R s) - R s) +
        σ * α * ((s.u' (L s) - L s) + ρ * (s.v' (R s) - R s))) := by
  simp only [sum]
  rw [p.first.correction ρ σ ρ (L p.first) (R p.first),
    p.second.correction ρ σ _ (L p.second) (R p.second),
    p.third.correction ρ σ _ (L p.third) (R p.third)]

/-- The six per-site consistency predicates imply exact equality of
the two contracted sums. With the public image checks they also fix
the split and all three cubic evaluations at each of the three sites. -/
theorem complete (e₁ : p.first.early) (e₂ : p.second.early) (e₃ : p.third.early)
    (l₁ : p.first.late) (l₂ : p.second.late) (l₃ : p.third.late)
    (i₁ : p.first.image) (i₂ : p.second.image) (i₃ : p.third.image) :
    (∀ ρ σ, p.sum ρ (fun s => s.value ρ σ) = p.sum ρ (fun s => s.target ρ σ)) ∧
    (p.first.split ∧ p.first.cubics) ∧
    (p.second.split ∧ p.second.cubics) ∧
    (p.third.split ∧ p.third.cubics) := by
  refine ⟨?_, p.first.consistency.mp ⟨e₁,l₁,i₁⟩, p.second.consistency.mp ⟨e₂,l₂,i₂⟩,
    p.third.consistency.mp ⟨e₃,l₃,i₃⟩⟩
  intro ρ σ
  simp only [sum,p.first.agreement e₁ l₁,p.second.agreement e₂ l₂,p.third.agreement e₃ l₃]

end Sites

/-- Finite prefix sum, in increasing coefficient order. -/
def total (f : Nat → K) : Nat → K
  | 0 => 0
  | n+1 => total f n + f n

def eval (z : K) (f : Nat → K) (n : Nat) : K :=
  total (fun j => (z^j) * f j) n

/-- The three late U coefficients at index j. -/
def uWeight (ρ σ z₁ z₂ z₃ : K) (j : Nat) : K :=
  wu σ ρ * z₁^j + wu σ (ρ^(3:Nat)) * z₂^j + wu σ (ρ^(5:Nat)) * z₃^j

def channel (ρ σ z₁ z₂ z₃ : K) (f : Nat → K) (n : Nat) : K :=
  wu σ ρ * eval z₁ f n + wu σ (ρ^(3:Nat)) * eval z₂ f n +
    wu σ (ρ^(5:Nat)) * eval z₃ f n

private theorem contract (ρ σ z₁ z₂ z₃ k : K) (f : Nat → K) (n : Nat) :
    total (fun j => (k * uWeight ρ σ z₁ z₂ z₃ j) * f j) n =
    k * channel ρ σ z₁ z₂ z₃ f n := by
  unfold channel eval
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => rw [total,ih]; simp only [total,uWeight]; grind

/-- The U and V rows have n coefficients each. The low and high pad
rows each have four and carry the opposite signs at indices 0 through 3. -/
theorem late_channels (ρ σ z₁ z₂ z₃ : K) (u v l r : Nat → K) (n : Nat) :
    let w := uWeight ρ σ z₁ z₂ z₃
    let c := channel ρ σ z₁ z₂ z₃
    total (fun j => w j * u j) n +
    total (fun j => (ρ * w j) * v j) n +
    total (fun j => (-w j) * l j) 4 +
    total (fun j => (-(ρ * w j)) * r j) 4 =
      (c u n - c l 4) + ρ * (c v n - c r 4) := by
  have a := contract ρ σ z₁ z₂ z₃ 1 u n
  have b := contract ρ σ z₁ z₂ z₃ ρ v n
  have d := contract ρ σ z₁ z₂ z₃ (-1) l 4
  have e := contract ρ σ z₁ z₂ z₃ (-ρ) r 4
  have one (x : K) : 1*x = x := by grind
  have neg (x y : K) : (-x)*y = -(x*y) := by grind
  simp only [one,neg] at a d e
  dsimp only
  simp only [neg]
  rw [a,b,d,e]
  grind

end Gap.Transpose
#print axioms Gap.Transpose.offset_weights
#print axioms Gap.Transpose.pair_weights
#print axioms Gap.Transpose.Site.transpose
#print axioms Gap.Transpose.Sites.corrected
#print axioms Gap.Transpose.Sites.joint
#print axioms Gap.Transpose.Sites.complete
#print axioms Gap.Transpose.late_channels
