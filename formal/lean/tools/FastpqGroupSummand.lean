import FastpqGroupWindows
import FastpqGroupScalar

/-! Both signed selections at one radix-16 digit. The variable reference
differs from the loaded extended point by the table scale factor. The
fixed reference differs from the recovered affine point by its Z. The
addition formula squares each scale before multiplying them together. -/
namespace Fastpq.Security.GroupSummand
open GroupPointBase (Extended view)
open GroupDouble (stretch)
open GroupCurve (Canonical)
open GroupDecoded (FinitePoint)
open GroupLookup (Stack sign negative)
open GroupRecode (Stream loop digit)
open GroupWindows (fixedAffine variablePoint summand)
open GroupAffine (coords)
open SignatureInput (Point prime add affine mul basePoint invert)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

/-- A concrete nonzero scale connects all four canonical coordinates. -/
structure Scaled (a b : Point) : Prop where
  canonical : Canonical a
  finite : FinitePoint b
  factor : ∃ k, k%prime ≠ 0 ∧ b = stretch k a

private theorem cancel (k x : Nat) (hk : k%prime ≠ 0) (hx : x < prime) :
    mul (invert k) (mul k x) = x := by
  rw [show mul k x = mul x k by unfold mul; rw [Nat.mul_comm],
    show mul (invert k) (mul x k) = mul (mul x k) (invert k) by unfold mul; rw [Nat.mul_comm],
    GroupInverse.unscale _ _ hk,Nat.mod_eq_of_lt hx]

theorem unscale {a b : Point} (h : Scaled a b) : FinitePoint a := by
  obtain ⟨⟨x,y,z,t⟩,hb,k,hk,rfl⟩ := h
  have inv : invert k%prime ≠ 0 := by
    apply GroupAffine.nonzero (b := k)
    rw [show mul (invert k) k = mul k (invert k) by unfold mul; rw [Nat.mul_comm]]
    exact GroupInverse.inverse k hk
  have eq : stretch (invert k) (stretch k a) = a := by
    simp only [stretch,cancel _ _ hk x,cancel _ _ hk y,cancel _ _ hk z,cancel _ _ hk t]
  exact eq ▸ GroupDecoded.stretch_finite _ _ inv hb

theorem positions {a b : Point} (h : Scaled a b) : coords a = coords b := by
  obtain ⟨k,hk,rfl⟩ := h.factor
  exact (GroupAffine.scaled k a hk).positions.symm

theorem combine {a b p q : Point} (left : Scaled a p) (right : Scaled b q) :
    Scaled (add a b) (add p q) := by
  obtain ⟨ca,hp,k,hk,rfl⟩ := left
  obtain ⟨cb,hq,l,hl,rfl⟩ := right
  have x : a.x ≤ a.y + prime := Nat.le_trans (Nat.le_of_lt ca.1) (Nat.le_add_left ..)
  have y : b.x ≤ b.y + prime := Nat.le_trans (Nat.le_of_lt cb.1) (Nat.le_add_left ..)
  exact ⟨GroupCurve.add_canonical _ _,GroupDecoded.add_finite _ _ hp hq,_,
    GroupAffine.product (GroupAffine.product hk hk) (GroupAffine.product hl hl),
    GroupCurve.stretch_add a b k l x y⟩

private theorem comm (a b : Nat) : mul a b = mul b a := by
  unfold mul
  rw [Nat.mul_comm]

theorem affine_scale {x y : Nat} {q : Point} (h : GroupPoint.AffineOf x y q)
    (hq : FinitePoint q) : Scaled (affine x y) q := by
  obtain ⟨hx,hy,lo,hi,ex,ey,et⟩ := h
  refine ⟨⟨hx,hy,show 1 < prime by decide,Nat.mod_lt _ (by decide)⟩,hq,q.z,?_,?_⟩
  · rw [Nat.mod_eq_of_lt hi]
    exact Nat.ne_of_gt lo
  · have ez : mul q.z 1 = q.z := by rw [mul,Nat.mul_one,Nat.mod_eq_of_lt hi]
    rw [← comm] at ex ey et
    simp only [stretch,affine,ex,ey,ez,et]

private theorem sign_canonical (a : Extended) (neg : Bool) : Canonical (sign neg (view a)) := by
  have h := GroupCurve.view_canonical a
  cases neg
  · exact h
  · exact ⟨Nat.mod_lt _ (by decide : 0 < prime),h.2.1,h.2.2.1,
      Nat.mod_lt _ (by decide : 0 < prime)⟩

theorem variable_scale {u s : Stack} {first : Extended} {k : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (i : Nat) (hi : i < 64) :
    Scaled (variablePoint s i) (GroupScalar.«variable» s (view first) i) := by
  have bound := GroupLookup.magnitude _ _ (hk.2 i hi)
  have pick := GroupAffine.selection built hp.1.2 _ bound (negative (loop i) (digit s false i))
  exact ⟨sign_canonical _ _,GroupScalar.variable_finite _ _ hp i,_,pick⟩

theorem fixed_scale {s : Stack} {t : Nat} (ht : Stream s true t)
    (i : Nat) (hi : i < 64) :
    Scaled (fixedAffine s i) (GroupScalar.fixed s basePoint i) :=
  affine_scale (GroupWindows.fixed _ _ (ht.2 i hi)).1
    (GroupScalar.fixed_finite _ _ GroupScalar.base i)

theorem summand_scale {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (i : Nat) (hi : i < 64) :
    Scaled (summand s i)
      (add (GroupScalar.«variable» s (view first) i) (GroupScalar.fixed s basePoint i)) :=
  combine (variable_scale built hp hk i hi) (fixed_scale ht i hi)

theorem summand_finite {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (i : Nat) (hi : i < 64) :
    FinitePoint (summand s i) :=
  unscale (summand_scale built hp hk ht i hi)

theorem summand_coords {u s : Stack} {first : Extended} {k t : Nat}
    (built : GroupBuild.Constructed u s first) (hp : FinitePoint (view first))
    (hk : Stream s false k) (ht : Stream s true t) (i : Nat) (hi : i < 64) :
    coords (summand s i) =
      coords (add (GroupScalar.«variable» s (view first) i) (GroupScalar.fixed s basePoint i)) :=
  positions (summand_scale built hp hk ht i hi)

def Checked : Prop :=
  ∀ u s first k t, GroupBuild.Constructed u s first → FinitePoint (view first) →
  Stream s false k → Stream s true t → ∀ i, i < 64 →
    let a := GroupScalar.«variable» s (view first) i
    let b := GroupScalar.fixed s basePoint i
    Scaled (variablePoint s i) a ∧ Scaled (fixedAffine s i) b ∧
    FinitePoint (variablePoint s i) ∧ FinitePoint (fixedAffine s i) ∧
    Scaled (summand s i) (add a b) ∧ FinitePoint (summand s i) ∧
    coords (summand s i) = coords (add a b)

theorem checked : Checked := by
  intro u s first k t built hp hk ht i hi
  have left := variable_scale built hp hk i hi
  have right := fixed_scale ht i hi
  have both := combine left right
  exact ⟨left,right,unscale left,unscale right,both,unscale both,positions both⟩

end Fastpq.Security.GroupSummand
