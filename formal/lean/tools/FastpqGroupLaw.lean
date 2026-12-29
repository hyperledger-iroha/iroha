import FastpqGroupDecoded
import FastpqGroupAffine

/-! The group used by the signature equation. Representatives have canonical
coordinates, satisfy the two Edwards equations and have nonzero Z.
The quotient identifies exactly the affine pairs read by the verifier. -/
namespace Fastpq.Security.GroupLaw
open SignatureInput (prime d Point add mul invert affine opposite)
open GroupDecoded (FinitePoint add_finite)
open GroupCurve (R r red_prod red_one)
open GroupAffine (coords)
set_option maxHeartbeats 2500000
set_option maxRecDepth 8192
local instance : NeZero prime := ⟨by decide⟩

/-- A quotient with a checked denominator. Keeping the inverse as a
witness lets the polynomial identities work over any commutative ring. -/
private structure Ratio {A : Type} [Lean.Grind.CommRing A] (x n d : A) : Prop where
  value : x*d = n
  unit : ∃ u, d*u = 1

private structure Sum {A : Type} [Lean.Grind.CommRing A] (c x y u v a b : A) : Prop where
  first : Ratio a (x*v+y*u) (1+c*(x*y)*(u*v))
  second : Ratio b (y*v+x*u) (1-c*(x*y)*(u*v))

section
variable {A : Type} [Lean.Grind.CommRing A] {c x y u v s t m n a b i j : A}

private theorem compare_ratios {x y a b f g : A}
    (l : Ratio x a f) (r : Ratio y b g) (h : a*g = b*f) : x = y := by
  obtain ⟨e,p,ep⟩ := l
  obtain ⟨d,q,eq⟩ := r
  grind

private theorem swap_sum (h : Sum c x y u v a b) : Sum c u v x y a b := by
  have e : u*y+v*x = x*v+y*u := by grind
  have z : v*y+u*x = y*v+x*u := by grind
  have k : c*(u*v)*(x*y) = c*(x*y)*(u*v) := by grind
  exact ⟨by rw [e,k]; exact h.first,by rw [z,k]; exact h.second⟩

private theorem unique_sum (p : Sum c x y u v a b) (q : Sum c x y u v i j) :
    a = i ∧ b = j :=
  ⟨compare_ratios p.first q.first rfl,compare_ratios p.second q.second rfl⟩

private theorem identity_sum (p : Sum c 0 1 x y a b) : a = x ∧ b = y := by
  have e := p.first.value
  have f := p.second.value
  constructor <;> grind

private theorem inverse_sum (curve : y*y-x*x = 1+c*((x*y)*(x*y))) (p : Sum c x y (-x) y a b) :
    a = 0 ∧ b = 1 := by
  obtain ⟨ex,ux,hx⟩ := p.first
  obtain ⟨ey,uy,hy⟩ := p.second
  constructor <;> grind

private theorem scale_ratio {z w g f : A} (row : Ratio a z w) (hg : ∃ u, g*u = 1)
    (hf : ∃ v, f*v = 1) : Ratio a (z*(g*f)) (w*(g*f)) := by
  obtain ⟨u,hu⟩ := hg
  obtain ⟨v,hv⟩ := hf
  obtain ⟨e,j,hj⟩ := row
  exact ⟨by rw [← Lean.Grind.Semiring.mul_assoc,e],⟨j*(u*v),by grind⟩⟩

/-- Clear both denominators of the inner sum at once. -/
private theorem nested (p : Sum c x y u v m n) (q : Sum c m n s t a b) :
    let z := x*v+y*u
    let w := y*v+x*u
    let g := 1+c*(x*y)*(u*v)
    let f := 1-c*(x*y)*(u*v)
    Ratio a (z*f*t+w*g*s) (g*f+c*(z*w)*(s*t)) ∧
    Ratio b (w*g*t+z*f*s) (g*f-c*(z*w)*(s*t)) := by
  dsimp only
  rw [← p.first.value,← p.second.value]
  have p1 := scale_ratio q.first p.first.unit p.second.unit
  have p2 := scale_ratio q.second p.first.unit p.second.unit
  have move {a x y z w : A} (h : Ratio a x y) (e : x=z) (f : y=w) : Ratio a z w := by rwa [← e,← f]
  refine ⟨move p1 ?_ ?_,move p2 ?_ ?_⟩ <;> grind

end

/-- The products in SignatureInput.add yield the two affine ratios.
The inverse of the output Z certifies both denominator factors. -/
private theorem evaluate {A : Type} [Lean.Grind.CommRing A]
    (c x y u v k : A) :
    let a := (y-x)*(v-u)
    let b := (y+x)*(v+u)
    let f := 2*1*1-2*c*(x*y*(u*v))
    let g := 2*1*1+2*c*(x*y*(u*v))
    f*g*k = 1 → Sum c x y u v ((b-a)*f*k) (g*(b+a)*k) := by
  dsimp only
  intro h
  let g := 1+c*(x*y)*(u*v)
  let f := 1-c*(x*y)*(u*v)
  have unit : g*f*(4*k) = 1 := by
    rw [← h]
    dsimp only [g,f]
    grind
  have ex : ((y+x)*(v+u)-(y-x)*(v-u))*(2*1*1-2*c*(x*y*(u*v)))*k =
      (x*v+y*u)*(f*(4*k)) := by unfold f; grind
  have ey : (2*1*1+2*c*(x*y*(u*v)))*((y+x)*(v+u)+(y-x)*(v-u))*k =
      (y*v+x*u)*(g*(4*k)) := by unfold g; grind
  rw [ex,ey]
  have a : g*(f*(4*k)) = 1 := by rw [← Lean.Grind.Semiring.mul_assoc,unit]
  have b : f*(g*(4*k)) = 1 := by rw [← Lean.Grind.Semiring.mul_assoc,Lean.Grind.CommSemiring.mul_comm f g,unit]
  have ratio {n t i : A} (e : t*i = 1) : Ratio (n*i) n t :=
    ⟨by rw [Lean.Grind.Semiring.mul_assoc,Lean.Grind.CommSemiring.mul_comm i t,e,Lean.Grind.Semiring.mul_one],
      i,e⟩
  exact ⟨ratio a,ratio b⟩

private def X (p : Point) := r (coords p).1
private def Y (p : Point) := r (coords p).2
private def normal (p : Point) := GroupDouble.stretch (invert p.z) p

private theorem inv (p : Point) (hp : FinitePoint p) : mul p.z (invert p.z) = 1 :=
  GroupInverse.inverse _ (by rw [Nat.mod_eq_of_lt hp.1.1.2.2.1]; exact hp.2)

private theorem inv_unit (p : Point) (hp : FinitePoint p) : invert p.z%prime ≠ 0 :=
  GroupAffine.nonzero (b := p.z) (by rw [mul,Nat.mul_comm]; exact inv p hp)

private theorem normal_finite (p : Point) (hp : FinitePoint p) : FinitePoint (normal p) :=
  GroupDecoded.stretch_finite _ _ (inv_unit p hp) hp

private theorem normal_xy (p : Point) :
    r (normal p).x = X p ∧ r (normal p).y = Y p := by
  simp only [normal,GroupDouble.stretch,X,Y,coords,mul,Nat.mul_comm (invert p.z),and_self]

private theorem normal_z (p : Point) (hp : FinitePoint p) : r (normal p).z = 1 := by
  change r (mul (invert p.z) p.z) = 1
  rw [show mul (invert p.z) p.z = 1 by rw [mul,Nat.mul_comm]; exact inv p hp,red_one]

private theorem shape (p : Point) (hp : FinitePoint p) :
    Y p*Y p-X p*X p = 1+r d*(X p*Y p*(X p*Y p)) ∧ r (normal p).t = X p*Y p := by
  have e := (GroupCurve.relation _).mp (normal_finite p hp).1.2
  rw [(normal_xy p).1,(normal_xy p).2,normal_z p hp,Lean.Grind.Semiring.one_mul,
    Lean.Grind.Semiring.one_mul] at e
  exact ⟨by rw [e.2]; exact e.1,e.2.symm⟩

/-- Normalize both inputs before evaluating the ratios. The product of
the squared scales cancels when the verifier divides by the output Z. -/
private theorem normal_sum (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    coords (add (normal p) (normal q)) = coords (add p q) := by
  have a := inv_unit p hp
  have b := inv_unit q hq
  have small (u : Point) (h : FinitePoint u) : u.x ≤ u.y+prime :=
    Nat.le_trans (Nat.le_of_lt h.1.1.1) (Nat.le_add_left ..)
  rw [normal,normal,GroupCurve.stretch_add _ _ _ _ (small p hp) (small q hq)]
  exact (GroupAffine.scaled _ _ (GroupAffine.product (GroupAffine.product a a)
    (GroupAffine.product b b))).positions

private theorem plus_r (a b : Nat) : r (a+b) = r a + r b := Fin.ext (Nat.add_mod _ _ _)
private theorem times_r (a b : Nat) : r (a*b) = r a * r b := Fin.ext (Nat.mul_mod _ _ _)
private theorem rem_r (a : Nat) : r (a%prime) = r a := Fin.ext (Nat.mod_mod _ _)
private theorem two_r : r 2 = 2 := rfl
private theorem sub_r (a b : Nat) (hb : b < prime) :
    r (SignatureInput.sub a b) = r a - r b := by
  apply Fin.ext
  change (a+prime-b)%prime%prime = (prime - b%prime + a%prime)%prime
  unfold prime at hb ⊢
  omega
private theorem diff_r (a b c e : Nat) :
    r (SignatureInput.sub (mul a b) (mul c e)) = r a * r b - r c * r e := by
  rw [sub_r _ (mul c e) (Nat.mod_lt _ (by decide)),red_prod,red_prod]

private theorem inputs (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    let a := (r p.y-r p.x)*(r q.y-r q.x)
    let b := (r p.y+r p.x)*(r q.y+r q.x)
    let f := 2*r p.z*r q.z-2*r d*(r p.t*r q.t)
    let g := 2*r p.z*r q.z+2*r d*(r p.t*r q.t)
    r (add p q).x = (b-a)*f ∧ r (add p q).y = g*(b+a) := by
  simp only [SignatureInput.add,diff_r,sub_r _ _ hp.1.1.1,sub_r _ _ hq.1.1.1,
    red_prod,rem_r,plus_r,times_r,two_r,and_self]

private theorem addition (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    Sum (r d) (X p) (Y p) (X q) (Y q) (X (add p q)) (Y (add p q)) := by
  have a := normal_finite p hp
  have b := normal_finite q hq
  have xy := inputs _ _ a b
  have z := congrArg r (inv _ (add_finite _ _ a b))
  rw [red_prod,GroupCurve.add_z,red_one] at z
  dsimp only at xy
  rw [(normal_xy p).1,(normal_xy p).2,(normal_xy q).1,(normal_xy q).2,
    (shape p hp).2,(shape q hq).2,normal_z p hp,normal_z q hq] at xy
  rw [(shape p hp).2,(shape q hq).2,normal_z p hp,normal_z q hq] at z
  let w := add (normal p) (normal q)
  have ax : X (add p q) = r w.x * r (invert w.z) := by
    rw [X,← normal_sum p q hp hq]
    exact red_prod _ _
  have ay : Y (add p q) = r w.y * r (invert w.z) := by
    rw [Y,← normal_sum p q hp hq]
    exact red_prod _ _
  rw [ax,ay]
  unfold w
  rw [xy.1,xy.2]
  exact evaluate _ _ _ _ _ _ z

private theorem equal (p q : Point) : coords p = coords q ↔ X p = X q ∧ Y p = Y q := by
  have small (a b : Nat) : (r (mul a b)).val = mul a b := Nat.mod_mod _ _
  simp only [X,Y,coords,Fin.ext_iff,small,Prod.mk.injEq]

private theorem origin : X (affine 0 1) = 0 ∧ Y (affine 0 1) = 1 := by
  have i : invert 1 = 1 := (show (1:Nat)%prime=1 by decide).symm.trans
    (GroupInverse.unique 1 1 (by decide) (by decide)) |>.symm
  simp only [X,Y,coords,affine,i]
  constructor <;> decide

private theorem opposite_xy (p : Point) (hp : FinitePoint p) :
    X (opposite p) = -X p ∧ Y (opposite p) = Y p := by
  refine ⟨?_,rfl⟩
  simp only [X,coords,opposite,← SignatureInput.mul_minus_one _ hp.1.1.1,red_prod]
  rw [show r (prime-1) = -1 by decide,Lean.Grind.CommSemiring.mul_comm _ (-1),
    Lean.Grind.Ring.neg_mul,Lean.Grind.Semiring.one_mul,Lean.Grind.Ring.neg_mul]

theorem neutral_finite : FinitePoint (affine 0 1) := ⟨GroupCurve.neutral,by decide⟩

theorem opposite_finite (p : Point) (hp : FinitePoint p) : FinitePoint (opposite p) :=
  ⟨GroupCurve.opposite_coordinates _ hp.1,hp.2⟩

theorem add_congr (p q a b : Point) (hp : FinitePoint p) (hq : FinitePoint q)
    (ha : FinitePoint a) (hb : FinitePoint b) (e : coords p = coords a) (f : coords q = coords b) :
    coords (add p q) = coords (add a b) := by
  have h := addition p q hp hq
  obtain ⟨x,y⟩ := (equal p a).mp e
  obtain ⟨u,v⟩ := (equal q b).mp f
  rw [x,y,u,v] at h
  exact (equal _ _).mpr (unique_sum h (addition a b ha hb))

theorem opposite_congr (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q)
    (e : coords p = coords q) : coords (opposite p) = coords (opposite q) := by
  obtain ⟨x,y⟩ := (equal _ _).mp e
  have a := opposite_xy p hp
  have b := opposite_xy q hq
  rw [equal,a.1,a.2,x,y,b.1,b.2]
  exact ⟨rfl,rfl⟩

/-- Cross-multiplying the two parenthesizations leaves polynomial
identities in the three affine curve equations. -/
private theorem cross {A : Type} [Lean.Grind.CommRing A]
    (x y u v s t c : A)
    (p : y*y - x*x = 1 + c*((x*y)*(x*y)))
    (q : v*v - u*u = 1 + c*((u*v)*(u*v)))
    (r : t*t - s*s = 1 + c*((s*t)*(s*t))) :
    let a := x*v+y*u
    let b := y*v+x*u
    let g := 1+c*(x*y)*(u*v)
    let f := 1-c*(x*y)*(u*v)
    let i := u*t+v*s
    let j := v*t+u*s
    let h := 1+c*(u*v)*(s*t)
    let k := 1-c*(u*v)*(s*t)
    (a*f*t+b*g*s)*(h*k+c*(i*j)*(x*y)) = (i*k*y+j*h*x)*(g*f+c*(a*b)*(s*t)) ∧
    (b*g*t+a*f*s)*(h*k-c*(i*j)*(x*y)) = (j*h*y+i*k*x)*(g*f-c*(a*b)*(s*t)) := by
  dsimp only
  constructor <;> grind

theorem add_assoc (p q w : Point) (hp : FinitePoint p) (hq : FinitePoint q) (hw : FinitePoint w) :
    coords (add (add p q) w) = coords (add p (add q w)) := by
  have l := nested (addition _ _ hp hq) (addition _ _ (add_finite _ _ hp hq) hw)
  have r' := nested (addition _ _ hq hw) (swap_sum (addition _ _ hp (add_finite _ _ hq hw)))
  have h := cross _ _ _ _ _ _ _ (shape p hp).1 (shape q hq).1 (shape w hw).1
  exact (equal _ _).mpr ⟨compare_ratios l.1 r'.1 h.1,compare_ratios l.2 r'.2 h.2⟩

theorem add_comm (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    coords (add p q) = coords (add q p) :=
  (equal _ _).mpr (unique_sum (swap_sum (addition _ _ hp hq)) (addition _ _ hq hp))

theorem add_left (p : Point) (hp : FinitePoint p) :
    coords (add (affine 0 1) p) = coords p := by
  have h := addition _ _ neutral_finite hp
  rw [origin.1,origin.2] at h
  exact (equal _ _).mpr (identity_sum h)

theorem add_cancel (p : Point) (hp : FinitePoint p) :
    coords (add p (opposite p)) = coords (affine 0 1) := by
  have h := addition _ _ hp (opposite_finite _ hp)
  rw [(opposite_xy p hp).1,(opposite_xy p hp).2] at h
  rw [equal,origin.1,origin.2]
  exact inverse_sum (shape p hp).1 h

/-- The finite coordinates represent the same group element exactly
when the verifier recovers the same two affine coordinates. -/
private def projective : Setoid {p : Point // FinitePoint p} where
  r a b := coords a.val = coords b.val
  iseqv := ⟨fun _ => rfl,fun e => e.symm,fun e f => e.trans f⟩

def Element := Quotient projective

def ofPoint (p : Point) (hp : FinitePoint p) : Element := Quotient.mk projective ⟨p,hp⟩
def zero := ofPoint _ neutral_finite

theorem of_eq (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    ofPoint p hp = ofPoint q hq ↔ coords p = coords q :=
  ⟨fun h => Quotient.exact h,fun h => Quotient.sound h⟩

def plus (a b : Element) : Element :=
  Quotient.liftOn₂ (s₁ := projective) (s₂ := projective) a b
    (fun p q => ofPoint _ (add_finite _ _ p.2 q.2))
    (fun p q u v e f => (of_eq _ _ _ _).mpr (add_congr _ _ _ _ p.2 q.2 u.2 v.2 e f))

def neg (a : Element) : Element :=
  Quotient.liftOn (s := projective) a (fun p => ofPoint _ (opposite_finite _ p.2))
    (fun p q e => (of_eq _ _ _ _).mpr (opposite_congr _ _ p.2 q.2 e))

theorem of_neutral : ofPoint (affine 0 1) neutral_finite = zero := rfl

theorem of_add (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    ofPoint (add p q) (add_finite _ _ hp hq) = plus (ofPoint p hp) (ofPoint q hq) := rfl

theorem of_opposite (p : Point) (hp : FinitePoint p) :
    ofPoint (opposite p) (opposite_finite _ hp) = neg (ofPoint p hp) := rfl

theorem comm (a b : Element) : plus a b = plus b a := by
  refine Quotient.inductionOn₂ (s₁ := projective) (s₂ := projective) a b ?_
  intro p q
  exact (of_eq _ _ (add_finite _ _ p.2 q.2) (add_finite _ _ q.2 p.2)).mpr (add_comm _ _ p.2 q.2)

theorem left (a : Element) : plus zero a = a := by
  refine Quotient.inductionOn (s := projective) a ?_
  intro p
  exact (of_eq _ _ (add_finite _ _ neutral_finite p.2) p.2).mpr (add_left _ p.2)

theorem cancel (a : Element) : plus a (neg a) = zero := by
  refine Quotient.inductionOn (s := projective) a ?_
  intro p
  exact (of_eq _ _ (add_finite _ _ p.2 (opposite_finite _ p.2))
    neutral_finite).mpr (add_cancel _ p.2)

theorem assoc (a b c : Element) : plus (plus a b) c = plus a (plus b c) := by
  refine Quotient.inductionOn₃ (s₁ := projective) (s₂ := projective) (s₃ := projective) a b c ?_
  intro p q w
  exact (of_eq _ _ (add_finite _ _ (add_finite _ _ p.2 q.2) w.2)
    (add_finite _ _ p.2 (add_finite _ _ q.2 w.2))).mpr (add_assoc _ _ _ p.2 q.2 w.2)

def Checked : Prop :=
  (∀ p q hp hq, ofPoint p hp = ofPoint q hq ↔ coords p = coords q) ∧
  (∀ p q hp hq, ofPoint (add p q) (add_finite p q hp hq) = plus (ofPoint p hp) (ofPoint q hq)) ∧
  (∀ p hp, ofPoint (opposite p) (opposite_finite p hp) = neg (ofPoint p hp)) ∧
  (∀ a b c, plus (plus a b) c = plus a (plus b c)) ∧
  (∀ a b, plus a b = plus b a) ∧ (∀ a, plus zero a = a) ∧ ∀ a, plus a (neg a) = zero

theorem checked : Checked :=
  ⟨of_eq,of_add,of_opposite,assoc,comm,left,cancel⟩

end Fastpq.Security.GroupLaw
