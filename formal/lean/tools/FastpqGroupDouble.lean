import FastpqGroupPointBase
import FastpqGroupSquare

/-! Graviola 0.4.5, low/aarch64/edwards25519_scalarmuldouble.rs.
The two doubling routines reuse five 32-byte stack slots. Both ignore
the input W. The in-place pdouble leaves W untouched until epdouble
writes it on the fourth doubling of the window. -/
namespace Fastpq.Security.GroupDouble
open GroupScan (Field unpack)
open GroupWords (Fits)
open GroupPointBase (Extended Bounded Tight view val times times_eq)
open GroupLinear (add sub twice)
open SignatureInput (Point prime mul)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

def sqr (a : Field) := GroupReduce.reduce false (GroupSquare.square a)

theorem sqr_eq (a : Field) (ha : Fits a) :
    Tight (sqr a) ∧ val (sqr a) = mul (val a) (val a) := by
  obtain ⟨ok,lt,e⟩ := GroupReduce.weak (GroupSquare.correct a ha)
  exact ⟨⟨ok,lt⟩,e.trans (Nat.mul_mod _ _ _)⟩

/-- Stack-slot order in epdouble and pdouble. Keeping the operations
as parameters lets the schedule proof use their individual bounds. -/
private def routine (sqr twice : Field → Field) (add sub times : Field → Field → Field)
    (extended : Bool) (p : Extended) : Extended :=
  let t0 := add p.x p.y
  let t1 := sqr p.z
  let t2 := sqr p.x
  let t3 := sqr p.y
  let t1 := twice t1
  let t0 := sqr t0
  let t4 := add t2 t3
  let t2 := sub t2 t3
  let t3 := add t1 t2
  let t1 := sub t4 t0
  let y := times t2 t4
  let z := times t3 t2
  let w := if extended then times t1 t4 else p.w
  let x := times t1 t3
  ⟨x,y,z,w⟩

def run := routine sqr twice add sub times
def epdouble := run true
def pdouble := run false

/-- A = X², B = Y², H = A+B, D = A−B, F = 2Z²+D and E = −2XY. -/
def formula (p : Point) : Point :=
  let a := mul p.x p.x
  let b := mul p.y p.y
  let h := (a+b)%prime
  let d := SignatureInput.sub a b
  let f := ((2*mul p.z p.z)%prime + d)%prime
  let s := (p.x+p.y)%prime
  let e := SignatureInput.sub h (mul s s)
  ⟨mul e f,mul d h,mul f d,mul e h⟩

private theorem sum_eq (a b : Field) (ha : Fits a) (hb : Fits b)
    (h : unpack a < 2*prime ∨ unpack b < 2*prime) :
    Fits (add a b) ∧ val (add a b) = (val a + val b)%prime := by
  obtain ⟨fit,e⟩ := GroupLinear.add_mod a b ha hb h
  exact ⟨fit,e.trans (Nat.add_mod _ _ _)⟩

private theorem twice_eq (a : Field) (ha : Tight a) :
    Fits (twice a) ∧ val (twice a) = (2*val a)%prime := by
  obtain ⟨fit,e⟩ := GroupLinear.twice_mod a ha.1 ha.2
  exact ⟨fit,e.trans (Nat.mul_mod_mod _ _ _).symm⟩

private theorem sub_eq (a b : Field) (ha : Fits a) (hb : Tight b) :
    Fits (sub a b) ∧ val (sub a b) = SignatureInput.sub (val a) (val b) :=
  GroupLinear.sub_mod a b ha hb.1 (Nat.le_of_lt hb.2)

private theorem app2 {a b c d : Nat} (f : Nat → Nat → Nat)
    (h : a = b) (k : c = d) : f a c = f b d := by rw [h,k]
private theorem pack_eq {a b c d x y z t : Nat}
    (h : a = x) (k : b = y) (l : c = z) (m : d = t) :
    Point.mk a b c d = Point.mk x y z t := by rw [h,k,l,m]

private theorem evaluate
    (sqr twice : Field → Field) (add sub times : Field → Field → Field)
    (sqr_eq : ∀ a, Fits a → Tight (sqr a) ∧ val (sqr a) = mul (val a) (val a))
    (twice_eq : ∀ a, Tight a → Fits (twice a) ∧ val (twice a) = (2*val a)%prime)
    (sum_eq : ∀ a b, Fits a → Fits b → (unpack a < 2*prime ∨ unpack b < 2*prime) →
      Fits (add a b) ∧ val (add a b) = (val a + val b)%prime)
    (sub_eq : ∀ a b, Fits a → Tight b → Fits (sub a b) ∧
      val (sub a b) = SignatureInput.sub (val a) (val b))
    (sub_lt : ∀ a b, Fits a → Fits b → unpack a < 2*prime → unpack b ≤ 2*prime →
      unpack (sub a b) < 2*prime)
    (times_eq : ∀ a b, Fits a → Fits b → Tight (times a b) ∧
      val (times a b) = mul (val a) (val b))
    (p : Extended) (hx : Fits p.x) (hy : Fits p.y) (hz : Fits p.z)
    (h : unpack p.x < 2*prime ∨ unpack p.y < 2*prime) :
    Bounded (routine sqr twice add sub times true p) ∧
      view (routine sqr twice add sub times true p) = formula (view p) := by
  obtain ⟨sum,es⟩ := sum_eq _ _ hx hy h
  obtain ⟨zz,ez⟩ := sqr_eq _ hz
  obtain ⟨xx,ex⟩ := sqr_eq _ hx
  obtain ⟨yy,ey⟩ := sqr_eq _ hy
  obtain ⟨cc,ec⟩ := twice_eq _ zz
  obtain ⟨ss,ess⟩ := sqr_eq _ sum
  obtain ⟨hh,eh⟩ := sum_eq _ _ xx.1 yy.1 (.inl xx.2)
  obtain ⟨dd,ed⟩ := sub_eq _ _ xx.1 yy
  have lt := sub_lt _ _ xx.1 yy.1 xx.2 (Nat.le_of_lt yy.2)
  obtain ⟨ff,ef⟩ := sum_eq _ _ cc dd (.inr lt)
  obtain ⟨ee,eeq⟩ := sub_eq _ _ hh ss
  obtain ⟨y,ry⟩ := times_eq _ _ dd hh
  obtain ⟨z,rz⟩ := times_eq _ _ ff dd
  obtain ⟨w,rw'⟩ := times_eq _ _ ee hh
  obtain ⟨x,rx⟩ := times_eq _ _ ee ff
  let plus := fun a b : Nat => (a+b)%prime
  have h1 := eh.trans (app2 plus ex ey)
  have d1 := ed.trans (app2 SignatureInput.sub ex ey)
  have c1 := ec.trans (congrArg (fun n : Nat => (2*n)%prime) ez)
  have f1 := ef.trans (app2 plus c1 d1)
  have e1 := eeq.trans (app2 SignatureInput.sub h1 (ess.trans (app2 mul es es)))
  exact ⟨⟨x,y,z,w⟩,pack_eq (rx.trans (app2 mul e1 f1)) (ry.trans (app2 mul d1 h1))
    (rz.trans (app2 mul f1 d1)) (rw'.trans (app2 mul e1 h1))⟩

/-- Only the initial sum needs a small input. The two possibly loose
intermediates 2Z² and X²+Y² are never treated as reduced words. -/
theorem correct (p : Extended) (hx : Fits p.x) (hy : Fits p.y) (hz : Fits p.z)
    (h : unpack p.x < 2*prime ∨ unpack p.y < 2*prime) :
    Bounded (epdouble p) ∧ view (epdouble p) = formula (view p) :=
  evaluate sqr twice add sub times sqr_eq twice_eq sum_eq sub_eq GroupLinear.sub_lt times_eq p hx hy hz h

theorem extended (p : Extended) (hp : Bounded p) :
    Bounded (epdouble p) ∧ view (epdouble p) = formula (view p) :=
  correct p hp.1.1 hp.2.1.1 hp.2.2.1.1 (.inl hp.1.2)

theorem partial_eq (p : Extended) : pdouble p = { epdouble p with w := p.w } := rfl

theorem three_coordinates (p : Extended) (hp : Bounded p) :
    Bounded (pdouble p) ∧ view (pdouble p) = { formula (view p) with t := (view p).t } := by
  obtain ⟨h,e⟩ := extended p hp
  rw [partial_eq,← e]
  exact ⟨⟨h.1,h.2.1,h.2.2.1,hp.2.2.2⟩,rfl⟩

/-- The accumulator window doubles three times without using W. The final
extended doubling reconstructs the fourth coordinate from X, Y and Z. -/
def window (p : Extended) := epdouble (pdouble (pdouble (pdouble p)))

private theorem ignoreT {a b : Point} {t : Nat} (e : a = {b with t := t}) :
    formula a = formula b := by rw [e]; rfl

theorem window_eq (p : Extended) (hp : Bounded p) :
    Bounded (window p) ∧
    view (window p) = formula (formula (formula (formula (view p)))) := by
  obtain ⟨h1,e1⟩ := three_coordinates p hp
  obtain ⟨h2,e2⟩ := three_coordinates _ h1
  obtain ⟨h3,e3⟩ := three_coordinates _ h2
  obtain ⟨h4,e4⟩ := extended _ h3
  have f1 : formula (view (pdouble p)) = formula (formula (view p)) :=
    ignoreT (b := formula (view p)) e1
  have f2 : formula (view (pdouble (pdouble p))) = formula (formula (formula (view p))) :=
    (ignoreT (b := formula (view (pdouble p))) e2).trans (congrArg formula f1)
  have f3 := ignoreT (b := formula (view (pdouble (pdouble p)))) e3
  exact ⟨h4,e4.trans (f3.trans (congrArg formula f2))⟩

/- The field identities below need only a commutative ring. The modulus
and every coordinate still come from SignatureInput. -/
private abbrev R := Fin prime
local instance : NeZero prime := ⟨by decide⟩

private def r (n : Nat) : R := Fin.ofNat prime n
private def pack (x y z t : R) : Point := ⟨x.val,y.val,z.val,t.val⟩

private theorem sum_r (a b : R) : (a.val + b.val)%prime = (a+b).val := rfl
private theorem mul_r (a b : R) : mul a.val b.val = (a*b).val := rfl
private theorem sub_r (a b : R) : SignatureInput.sub a.val b.val = (a-b).val := by
  rw [SignatureInput.sub,Fin.val_sub]
  rw [Nat.add_sub_assoc (Nat.le_of_lt b.isLt),Nat.add_comm]

private theorem twice_r (a : R) : 2*a.val%prime = (2*a).val := rfl
private theorem scalar_r (n : Nat) (a : R) : mul n a.val = (r n*a).val :=
  (Nat.mod_mul_mod _ _ _).symm
private theorem of_mul (a b : Nat) : r (a*b) = r a * r b :=
  Fin.ext (Nat.mul_mod _ _ _)
private theorem of_val (a : R) : r a.val = a := Fin.ext (Nat.mod_eq_of_lt a.isLt)
private theorem of_two : r 2 = 2 := rfl

private theorem formula_r (x y z t : R) :
    formula (pack x y z t) =
      let h := x*x+y*y
      let e := h-(x+y)*(x+y)
      let u := x*x-y*y
      let f := 2*(z*z)+u
      pack (e*f) (u*h) (f*u) (e*h) := by
  simp only [formula,pack,mul_r,sum_r,sub_r,twice_r]

private theorem add_r (x y z t : R) :
    SignatureInput.add (pack x y z t) (pack x y z t) =
      let a := (y-x)*(y-x)
      let b := (y+x)*(y+x)
      let c := 2*r SignatureInput.d*(t*t)
      let k := 2*z*z
      pack ((b-a)*(k-c)) ((k+c)*(b+a)) ((k-c)*(k+c)) ((b-a)*(b+a)) := by
  have plus : mul (y.val+x.val) (y.val+x.val) = ((y+x)*(y+x)).val :=
    Nat.mul_mod _ _ _
  simp only [SignatureInput.add,pack,plus,sub_r,scalar_r,of_mul,of_val,of_two,sum_r]

/-- Multiplying each extended coordinate by the same scalar. -/
def stretch (k : Nat) (p : Point) : Point :=
  ⟨mul k p.x,mul k p.y,mul k p.z,mul k p.t⟩

private theorem stretch_r (k : Nat) (x y z t : R) :
    stretch k (pack x y z t) = pack (r k*x) (r k*y) (r k*z) (r k*t) := by
  simp only [stretch,pack,scalar_r]

/-- The extended Edwards equation Y²−X² = Z²+dT² in the signing field. -/
def Equation (p : Point) : Prop :=
  SignatureInput.sub (mul p.y p.y) (mul p.x p.x) =
    (mul p.z p.z + mul SignatureInput.d (mul p.t p.t))%prime

private theorem equation_r (x y z t : R) :
    Equation (pack x y z t) ↔ y*y - x*x = z*z + r SignatureInput.d * (t*t) := by
  simp only [Equation,pack,sub_r,scalar_r,of_val,sum_r,Fin.ext_iff]

private theorem asR (x : Field) : (r (val x)).val = val x :=
  Nat.mod_mod _ _

private theorem asPoint (p : Extended) :
    view p = pack (r (val p.x)) (r (val p.y)) (r (val p.z)) (r (val p.w)) := by
  simp only [view,pack,asR]

/-- A doubling is homogeneous of degree four. Track the normalization
of each successive self-addition in the signing equation. -/
def scaleStep (k : Nat) := mul (prime-4) (mul (mul k k) (mul k k))
def signing (p : Point) := SignatureInput.add p p

private theorem factor_step {A : Type} [Lean.Grind.CommRing A]
    (x y z t d k : A) (curve : y*y - x*x = z*z + d*(t*t)) :
    let a := (k*y-k*x)*(k*y-k*x)
    let b := (k*y+k*x)*(k*y+k*x)
    let c := 2*d*(k*t*(k*t))
    let g := 2*(k*z)*(k*z)
    let h := x*x+y*y
    let e := h-(x+y)*(x+y)
    let u := x*x-y*y
    let f := 2*(z*z)+u
    let m := -4*(k*k*(k*k))
    (b-a)*(g-c) = m*(e*f) ∧ (g+c)*(b+a) = m*(u*h) ∧
      (g-c)*(g+c) = m*(f*u) ∧ (b-a)*(b+a) = m*(e*h) := by
  dsimp only
  refine ⟨?_,?_,?_,?_⟩ <;> grind

private theorem mod_r (a b : Nat) : r (mul a b) = r a * r b :=
  Fin.ext ((Nat.mod_mod _ _).trans (Nat.mul_mod _ _ _))

private theorem scaled_r (k : Nat) (x y z t : R)
    (curve : y*y - x*x = z*z + r SignatureInput.d * (t*t)) :
    signing (stretch k (pack x y z t)) =
      stretch (scaleStep k) (formula (pack x y z t)) := by
  rw [signing,stretch_r,add_r,formula_r]
  dsimp only
  have four : r (prime-4) = -4 := by decide
  rw [stretch_r,scaleStep,mod_r,mod_r,mod_r,four]
  obtain ⟨h₁,h₂,h₃,h₄⟩ := factor_step x y z t (r SignatureInput.d) (r k) curve
  rw [h₁,h₂,h₃,h₄]

theorem scaled (p : Extended) (k : Nat) (hp : Bounded p) (curve : Equation (view p)) :
    signing (stretch k (view p)) = stretch (scaleStep k) (view (epdouble p)) := by
  rw [(extended p hp).2,asPoint]
  rw [asPoint,equation_r] at curve
  exact scaled_r _ _ _ _ _ curve

private theorem unit (p : Extended) : stretch 1 (view p) = view p := by
  simp only [stretch,view,val,SignatureInput.mul,Nat.one_mul,Nat.mod_mod]

/-- SignatureInput doubles by adding a point to itself. Its homogeneous
coordinates are all −4 times the ones produced by epdouble. -/
theorem projective (p : Extended) (hp : Bounded p) (curve : Equation (view p)) :
    SignatureInput.add (view p) (view p) = stretch (prime-4) (view (epdouble p)) := by
  have e := scaled p 1 hp curve
  rw [unit,show scaleStep 1 = prime-4 by decide] at e
  exact e

/-- An explicit inverse of the change of coordinates. -/
theorem inverse : mul ((prime-1)/4) (prime-4) = 1 := by decide

private theorem cancel (a b : Nat) (inv : mul a b = 1) (p : Extended) :
    stretch a (stretch b (view p)) = view p := by
  have one (x : Field) : mul a (mul b (val x)) = val x := by
    rw [SignatureInput.mul,SignatureInput.mul,Nat.mul_mod_mod,← Nat.mul_assoc,
      ← Nat.mod_mul_mod]
    change (mul a b * val x)%prime = val x
    rw [inv,Nat.one_mul]
    exact Nat.mod_mod _ _
  simp only [stretch,view,one]

theorem recovered (p : Extended) (hp : Bounded p) (curve : Equation (view p)) :
    view (epdouble p) = stretch ((prime-1)/4) (SignatureInput.add (view p) (view p)) := by
  rw [projective p hp curve,cancel _ _ inverse]

/-- The two homogeneous equations used when chaining doubling routines. -/
def Relations (p : Point) : Prop :=
  Equation p ∧ mul p.x p.y = mul p.z p.t

private theorem relations_r (x y z t : R) :
    Relations (pack x y z t) ↔
      y*y - x*x = z*z + r SignatureInput.d*(t*t) ∧ x*y = z*t := by
  rw [Relations,equation_r]
  simp only [pack,mul_r,Fin.ext_iff]

private theorem doubled_relations {A : Type} [Lean.Grind.CommRing A]
    (x y z t d : A) (curve : y*y - x*x = z*z + d*(t*t)) (xy : x*y = z*t) :
    let h := x*x+y*y
    let e := h-(x+y)*(x+y)
    let u := x*x-y*y
    let f := 2*(z*z)+u
    (u*h)*(u*h) - (e*f)*(e*f) = (f*u)*(f*u) + d*((e*h)*(e*h)) ∧
      (e*f)*(u*h) = (f*u)*(e*h) := by
  dsimp only
  have a : x*x-y*y = -(z*z + d*(t*t)) := by grind
  have b : x*x+y*y - (x+y)*(x+y) = -2*(z*t) := by grind
  rw [a,b]
  constructor <;> grind

private theorem preserve_r (x y z t : R) (h : Relations (pack x y z t)) :
    Relations (formula (pack x y z t)) := by
  rw [relations_r] at h
  rw [formula_r]
  dsimp only
  rw [relations_r]
  exact doubled_relations _ _ _ _ _ h.1 h.2

theorem preserve (p : Extended) (hp : Bounded p) (h : Relations (view p)) :
    Relations (view (epdouble p)) := by
  rw [(extended p hp).2,asPoint]
  rw [asPoint] at h
  exact preserve_r _ _ _ _ h

private theorem full (p : Extended) (hp : Bounded p) :
    view (epdouble (epdouble (epdouble (epdouble p)))) = view (window p) := by
  obtain ⟨h1,e1⟩ := extended p hp
  obtain ⟨h2,e2⟩ := extended _ h1
  obtain ⟨h3,e3⟩ := extended _ h2
  obtain ⟨_,e4⟩ := extended _ h3
  have f2 := e2.trans (congrArg formula e1)
  have f3 := e3.trans (congrArg formula f2)
  exact (e4.trans (congrArg formula f3)).trans (window_eq p hp).2.symm

/-- The exponent of −4 goes from 1 to 5 to 21 to 85. -/
def windowFactor := scaleStep (scaleStep (scaleStep (prime-4)))

theorem window_inverse : mul (((prime-1)/4)^85) windowFactor = 1 := by decide

theorem window_projective (p : Extended) (hp : Bounded p) (h : Relations (view p)) :
    Relations (view (window p)) ∧
    signing (signing (signing (signing (view p)))) = stretch windowFactor (view (window p)) := by
  have b1 := (extended p hp).1
  have b2 := (extended _ b1).1
  have b3 := (extended _ b2).1
  have r1 := preserve _ hp h
  have r2 := preserve _ b1 r1
  have r3 := preserve _ b2 r2
  have r4 := preserve _ b3 r3
  have a1 : signing (view p) = stretch (prime-4) (view (epdouble p)) := projective _ hp h.1
  have a2 := (congrArg signing a1).trans (scaled _ _ b1 r1.1)
  have a3 := (congrArg signing a2).trans (scaled _ _ b2 r2.1)
  have a4 := (congrArg signing a3).trans (scaled _ _ b3 r3.1)
  have eq := full p hp
  exact ⟨(congrArg Relations eq).mp r4,a4.trans (congrArg (stretch windowFactor) eq)⟩

theorem window_recovered (p : Extended) (hp : Bounded p) (h : Relations (view p)) :
    view (window p) = stretch (((prime-1)/4)^85)
      (signing (signing (signing (signing (view p))))) := by
  rw [(window_projective p hp h).2,cancel _ _ window_inverse]

end Fastpq.Security.GroupDouble
