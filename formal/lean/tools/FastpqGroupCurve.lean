import FastpqGroupDouble

/-! Extended Edwards coordinates through the signing equation. A coordinate
is represented by its residue. The subtraction on natural numbers in
SignatureInput.add needs an explicit bound to avoid truncation. -/
namespace Fastpq.Security.GroupCurve
open GroupPointBase (Extended view)
open GroupDouble (Relations Equation stretch)
open SignatureInput (prime d Point mul square add neg opposite affine scale scaleBits
  basePoint)
set_option maxHeartbeats 2400000
set_option maxRecDepth 16384

def Canonical (p : Point) :=
  p.x < prime ∧ p.y < prime ∧ p.z < prime ∧ p.t < prime

def Coordinates (p : Point) := Canonical p ∧ Relations p

abbrev R := Fin prime
local instance : NeZero prime := ⟨by decide⟩
def r (a : Nat) : R := Fin.ofNat prime a

private theorem red_add (a b : Nat) : r (a+b) = r a + r b := Fin.ext (Nat.add_mod _ _ _)
private theorem red_mul (a b : Nat) : r (a*b) = r a * r b := Fin.ext (Nat.mul_mod _ _ _)
private theorem red_mod (a : Nat) : r (a%prime) = r a := Fin.ext (Nat.mod_mod _ _)
theorem red_prod (a b : Nat) : r (mul a b) = r a * r b := by
  rw [SignatureInput.mul,red_mod,red_mul]

private theorem red_sub (a b : Nat) (hb : b ≤ a + prime) :
    r (SignatureInput.sub a b) = r a - r b := by
  apply Fin.ext
  change (a+prime-b)%prime%prime = (prime - b%prime + a%prime)%prime
  unfold prime at hb ⊢
  omega

private theorem red_diff (a b c e : Nat) :
    r (SignatureInput.sub (mul a b) (mul c e)) = r a * r b - r c * r e := by
  rw [red_sub,red_prod,red_prod]
  exact Nat.le_trans (Nat.le_of_lt (Nat.mod_lt _ (by decide : 0 < prime))) (Nat.le_add_left ..)

private theorem red_neg (a : Nat) (ha : a < prime) : r (neg a) = -r a := by
  rw [← SignatureInput.mul_minus_one _ ha,red_prod,show r (prime-1) = -1 by decide]
  grind

private theorem red_two : r 2 = 2 := rfl
theorem red_one : r 1 = 1 := rfl

private theorem same (a b : Nat) (ha : a < prime) (hb : b < prime) : a = b ↔ r a = r b := by
  rw [Fin.ext_iff]
  change a = b ↔ a%prime = b%prime
  rw [Nat.mod_eq_of_lt ha,Nat.mod_eq_of_lt hb]

private theorem bound (a b : Nat) : mul a b < prime := Nat.mod_lt _ (by decide)

theorem relation (p : Point) : Relations p ↔
    r p.y*r p.y - r p.x*r p.x = r p.z*r p.z + r d*(r p.t*r p.t) ∧
    r p.x*r p.y = r p.z*r p.t := by
  have diff (a b : Nat) : SignatureInput.sub a b < prime := Nat.mod_lt _ (by decide)
  rw [Relations,Equation,same _ _ (diff _ _) (Nat.mod_lt _ (by decide)),
    same _ _ (bound _ _) (bound _ _)]
  simp only [red_diff,red_add,red_mod,red_prod]

private theorem law {A : Type} [Lean.Grind.CommRing A]
    (x y z t u v w s c : A) (p : y*y - x*x = z*z + c*(t*t)) (l : x*y = z*t)
    (q : v*v - u*u = w*w + c*(s*s)) (m : u*v = w*s) :
    let a := (y-x)*(v-u)
    let b := (y+x)*(v+u)
    let e := b-a
    let h := b+a
    let f := 2*z*w - 2*c*(t*s)
    let g := 2*z*w + 2*c*(t*s)
    (g*h)*(g*h) - (e*f)*(e*f) = (f*g)*(f*g) + c*((e*h)*(e*h)) ∧
    (e*f)*(g*h) = (f*g)*(e*h) := by
  dsimp only
  constructor <;> grind

/-- The two denominator factors in the homogeneous addition formula. -/
theorem add_z (p q : Point) :
    r (add p q).z =
      (2*r p.z*r q.z - 2*r d*(r p.t*r q.t)) *
      (2*r p.z*r q.z + 2*r d*(r p.t*r q.t)) := by
  simp only [SignatureInput.add,red_diff,red_prod,red_add,red_mod,red_mul,red_two]

theorem add_canonical (p q : Point) : Canonical (add p q) :=
  ⟨bound _ _,bound _ _,bound _ _,bound _ _⟩

theorem stretch_canonical (k : Nat) (p : Point) : Canonical (stretch k p) :=
  ⟨bound _ _,bound _ _,bound _ _,bound _ _⟩

theorem add_relations (p q : Point) (px : p.x ≤ p.y+prime) (qx : q.x ≤ q.y+prime)
    (hp : Relations p) (hq : Relations q) : Relations (add p q) := by
  rw [relation] at hp hq ⊢
  simp only [SignatureInput.add,red_sub _ _ px,red_sub _ _ qx,red_diff,red_prod,
    red_add,red_mod,red_mul,red_two]
  exact law _ _ _ _ _ _ _ _ _ hp.1 hp.2 hq.1 hq.2

theorem view_canonical (p : Extended) : Canonical (view p) :=
  ⟨Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide),
    Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide)⟩

private theorem subtractable {p : Point} (h : Canonical p) : p.x ≤ p.y + prime :=
  Nat.le_trans (Nat.le_of_lt h.1) (Nat.le_add_left ..)

theorem view_add (p q : Extended) (hp : Relations (view p)) (hq : Relations (view q)) :
    Relations (add (view p) (view q)) :=
  add_relations _ _ (subtractable (view_canonical p)) (subtractable (view_canonical q)) hp hq

theorem stretch_relations (k : Nat) (p : Point) (h : Relations p) :
    Relations (stretch k p) := by
  rw [relation] at h ⊢
  simp only [stretch,red_prod]
  obtain ⟨curve,link⟩ := h
  constructor <;> grind

private theorem ext {p q : Point} (hp : Canonical p) (hq : Canonical q)
    (x : r p.x = r q.x) (y : r p.y = r q.y) (z : r p.z = r q.z) (t : r p.t = r q.t) :
    p = q := by
  have a := (same _ _ hp.1 hq.1).mpr x
  have b := (same _ _ hp.2.1 hq.2.1).mpr y
  have c := (same _ _ hp.2.2.1 hq.2.2.1).mpr z
  have e := (same _ _ hp.2.2.2 hq.2.2.2).mpr t
  cases p; cases q
  simp_all only

theorem stretch_add (p q : Point) (a b : Nat)
    (px : p.x ≤ p.y+prime) (qx : q.x ≤ q.y+prime) :
    add (stretch a p) (stretch b q) =
    stretch (mul (mul a a) (mul b b)) (add p q) := by
  have sa := red_sub _ _ (subtractable (stretch_canonical a p))
  have sb := red_sub _ _ (subtractable (stretch_canonical b q))
  simp only [stretch] at sa sb
  apply ext (add_canonical _ _) (stretch_canonical _ _)
  all_goals
    simp only [SignatureInput.add,stretch,sa,sb,red_sub _ _ px,red_sub _ _ qx,red_diff,
      red_prod,red_add,red_mod,red_mul]
    grind

theorem view_stretch (p q : Extended) (a b : Nat) :
    add (stretch a (view p)) (stretch b (view q)) =
      stretch (mul (mul a a) (mul b b)) (add (view p) (view q)) :=
  stretch_add _ _ _ _ (subtractable (view_canonical p)) (subtractable (view_canonical q))

theorem add_coordinates (p q : Point) (hp : Coordinates p) (hq : Coordinates q) :
    Coordinates (add p q) :=
  ⟨add_canonical _ _,add_relations _ _ (subtractable hp.1) (subtractable hq.1) hp.2 hq.2⟩

theorem opposite_coordinates (p : Point) (hp : Coordinates p) : Coordinates (opposite p) := by
  obtain ⟨⟨x,y,z,t⟩,h⟩ := hp
  refine ⟨⟨Nat.mod_lt _ (by decide),y,z,Nat.mod_lt _ (by decide)⟩,?_⟩
  rw [relation] at h ⊢
  simp only [opposite,red_neg _ x,red_neg _ t]
  obtain ⟨curve,link⟩ := h
  constructor <;> grind

theorem affine_coordinates (x y : Nat) (hx : x < prime) (hy : y < prime)
    (cleared : mul (square x) ((mul d (square y) + 1)%prime) = SignatureInput.sub (square y) 1) :
    Coordinates (affine x y) := by
  refine ⟨⟨hx,hy,show 1 < prime by decide,bound _ _⟩,?_⟩
  have e := congrArg r cleared
  have h : 1 ≤ square y + prime := Nat.le_trans (by decide : 1 ≤ prime) (Nat.le_add_left ..)
  rw [red_sub _ _ h] at e
  simp only [SignatureInput.square,red_prod,red_mod,red_add,red_one] at e
  rw [relation]
  simp only [affine,red_prod,red_one]
  constructor <;> grind

theorem neutral : Coordinates (affine 0 1) := affine_coordinates _ _ (by decide) (by decide) (by decide)
theorem base : Coordinates basePoint := affine_coordinates _ _ (by decide) (by decide) (by decide)

theorem bits (n s : Nat) (p a : Point) (hp : Coordinates p) (ha : Coordinates a) :
    Coordinates (scaleBits n s p a) := by
  induction n generalizing s p a with
  | zero => exact ha
  | succ n ih =>
    rw [scaleBits]
    apply ih _ _ _ (add_coordinates _ _ hp hp)
    split
    · exact add_coordinates _ _ ha hp
    · exact ha

theorem scaled_coordinates (s : Nat) (p : Point) (hp : Coordinates p) :
    Coordinates (scale s p) :=
  bits _ _ _ _ hp neutral

def Checked : Prop :=
  Coordinates (affine 0 1) ∧ Coordinates basePoint ∧
  (∀ p q, Coordinates p → Coordinates q → Coordinates (add p q)) ∧
  (∀ p, Coordinates p → Coordinates (opposite p)) ∧
  (∀ k p, Relations p → Relations (stretch k p)) ∧
  (∀ p q a b, add (stretch a (view p)) (stretch b (view q)) =
    stretch (mul (mul a a) (mul b b)) (add (view p) (view q))) ∧
  ∀ s p, Coordinates p → Coordinates (scale s p)

theorem checked : Checked :=
  ⟨neutral,base,add_coordinates,opposite_coordinates,stretch_relations,view_stretch,
    scaled_coordinates⟩

end Fastpq.Security.GroupCurve
