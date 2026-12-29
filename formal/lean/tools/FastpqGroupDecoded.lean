import FastpqGroupCurve
import FastpqGroupInverse
import FastpqAffineArgs

/-! Decode the affine Edwards point used by the signature verifier and
show both homogeneous equations, including the negated-key input. -/
namespace Fastpq.Security.GroupDecoded
open NoritoProof (Bytes)
open SignatureInput (prime d Point square mul sub root invert affine decodePoint opposite
  pow58 canonicalBytes yPart signBit member)
open GroupCurve (Coordinates)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

/-- Euler's test on the actual coefficient, using the decoder's addition chain. -/
theorem nonsquare : d^((prime-1)/2)%prime = prime-1 := by
  have cert : SignatureInput.extend (pow58 d) 2 (square d) = prime-1 := by decide +kernel
  rw [SignatureInput.pow58_eq,show square d = d^2%prime by rw [square,mul,Nat.pow_two],
    SignatureInput.extend_power,show (prime-5)/8 * 2^2 + 2 = (prime-1)/2 by decide] at cert
  exact cert

private theorem even_power (n : Nat) : (prime-1)^(2*n)%prime = 1 := by
  rw [Nat.pow_mul,Nat.pow_mod,show (prime-1)^2%prime = 1 by decide,Nat.one_pow]
  decide

private theorem test (a b n : Nat) :
    (mul a (square b))^n%prime = mul (a^n%prime) (b^(2*n)%prime) := by
  rw [mul,← Nat.pow_mod,Nat.mul_pow,Nat.mul_mod, square,mul,← Nat.pow_mod,← Nat.pow_two,
    ← Nat.pow_mul]
  rfl

/-- A zero denominator would force dY² = −1. The half-power of that
product would be both 1 and −1, since Fermat gives Y^(p−1) = 1. -/
theorem denominator (y : Nat) : (mul d (square y)+1)%prime ≠ 0 := by
  intro bad
  have small : mul d (square y) < prime := Nat.mod_lt _ (by decide)
  have e : mul d (square y) = prime-1 := by
    unfold prime at small bad ⊢
    omega
  have nz : y%prime ≠ 0 := by
    intro zero
    rw [square,mul,mul,Nat.mul_mod y y,zero,Nat.zero_mul,Nat.zero_mod,
      Nat.mul_zero,Nat.zero_mod] at e
    exact (by decide : (0:Nat) ≠ prime-1) e
  have h := test d y ((prime-1)/2)
  rw [e,nonsquare,show 2*((prime-1)/2) = prime-1 by decide,
    GroupInverse.fermat _ nz,
    show (prime-1)/2 = 2*((prime-1)/4) by decide, even_power] at h
  exact (by decide : 1 ≠ mul (prime-1) 1) h

private theorem assoc (x y z : Nat) : mul (mul x y) z = mul x (mul y z) := by
  unfold mul
  rw [Nat.mod_mul_mod,Nat.mul_mod_mod,Nat.mul_assoc]

private theorem square_neg (x : Nat) (hx : x < prime) :
    square (SignatureInput.neg x) = square x := by
  rw [← SignatureInput.mul_minus_one x hx,SignatureInput.square_mul,
    show square (prime-1) = 1 by decide]
  rw [mul,Nat.mul_one]
  exact Nat.mod_mod _ _

private theorem recover {z x y : Nat} (hx : root z = some x) (hy : y < prime)
    (hz : z < prime) (eq : mul z ((mul d (square y)+1)%prime) = sub (square y) 1)
    (s : Nat) : Coordinates (affine (if x%2 = s then x else SignatureInput.neg x) y) := by
  have sq := SignatureInput.root_square hz hx
  have small := AffineArgs.bounded hx
  split
  · exact GroupCurve.affine_coordinates _ _ small hy (by rw [sq,eq])
  · exact GroupCurve.affine_coordinates _ _ (Nat.mod_lt _ (by decide)) hy
      (by rw [square_neg _ small,sq,eq])

private theorem cleared (y : Nat) :
    let den := (mul d (square y)+1)%prime
    mul (mul (sub (square y) 1) (invert den)) den = sub (square y) 1 := by
  let den := (mul d (square y)+1)%prime
  have inv : mul (invert den) den = 1 := by
    have nz : den%prime ≠ 0 := by rw [Nat.mod_mod]; exact denominator y
    have v := GroupInverse.inverse den nz
    rw [mul,Nat.mul_comm]
    exact v
  dsimp only
  rw [assoc,inv,mul,Nat.mul_one]
  exact Nat.mod_eq_of_lt (Nat.mod_lt _ (by decide))

private theorem accepted (pass : Bool) (z y s : Nat) (p : Point)
    (hy : y < prime) (hz : z < prime)
    (eq : mul z ((mul d (square y)+1)%prime) = sub (square y) 1)
    (ok : (do
      guard pass
      let x ← root z
      return affine (if x%2 = s then x else SignatureInput.neg x) y) = some p) :
    Coordinates p := by
  cases pass with
  | false => contradiction
  | true =>
    change (root z).bind (fun x =>
      some (affine (if x%2 = s then x else SignatureInput.neg x) y)) = some p at ok
    cases result : root z with
    | none => rw [result] at ok; contradiction
    | some x =>
      rw [result,Option.bind_some] at ok
      obtain rfl := Option.some.inj ok
      exact recover result hy hz eq s

theorem decoded {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    Coordinates p ∧ Coordinates (opposite p) := by
  have hy := (SignatureInput.strict ok).2.1
  have h := accepted (canonicalBytes key && member (yPart key)) _ _ (signBit key) p
    hy (Nat.mod_lt _ (by decide)) (cleared _) ok
  exact ⟨h,GroupCurve.opposite_coordinates p h⟩

theorem equation {key : Bytes} {p : Point} (ok : decodePoint key = some p) (k s : Nat) :
    Coordinates (SignatureInput.add (SignatureInput.scale k (opposite p))
      (SignatureInput.scale s SignatureInput.basePoint)) :=
  GroupCurve.add_coordinates _ _ (GroupCurve.scaled_coordinates _ _ (decoded ok).2)
    (GroupCurve.scaled_coordinates _ _ GroupCurve.base)

open GroupCurve (R r red_prod red_one)
local instance : NeZero prime := ⟨by decide⟩

private theorem residue_nonzero {x : Nat} (hx : x%prime ≠ 0) : r x ≠ 0 :=
  fun e => hx (congrArg Fin.val e)

private theorem residue_val (a : R) : r a.val = a := Fin.ext (Nat.mod_eq_of_lt a.isLt)

private theorem unit {a : R} (ha : a ≠ 0) : ∃ b : R, a*b = 1 := by
  have nz : a.val%prime ≠ 0 := by
    intro zero
    exact ha (Fin.ext ((Nat.mod_eq_of_lt a.isLt).symm.trans zero))
  have e := congrArg r (GroupInverse.inverse _ nz)
  rw [red_prod,residue_val,red_one] at e
  exact ⟨_,e⟩

private theorem remove_unit {A : Type} [Lean.Grind.CommRing A] {a b u : A}
    (hu : a*u = 1) (h : a*b = 0) : b = 0 := by grind

private theorem normalize {A : Type} [Lean.Grind.CommRing A] {a u : A} (b c : A)
    (hu : a*u = 1) (h : a*a + c*(b*b) = 0) : c*((b*u)*(b*u))+1 = 0 := by grind

private theorem rotate {A : Type} [Lean.Grind.CommRing A] (a b c : A) {i : A}
    (hi : i*i = -1) : a*a - c*(b*b) = a*a + c*((b*i)*(b*i)) := by grind

private theorem product {a b : R} (ha : a ≠ 0) (hb : b ≠ 0) : a*b ≠ 0 := by
  obtain ⟨u,hu⟩ := unit ha
  exact fun e => hb (remove_unit hu e)

private theorem denominator_r (k : R) : r d*(k*k) + 1 ≠ 0 := by
  have h := residue_nonzero (denominator k.val)
  have e : r (mul d (square k.val) + 1) = r (mul d (square k.val)) + r 1 :=
    Fin.ext (Nat.add_mod _ _ _)
  rw [e,square,red_prod,red_prod,residue_val,red_one] at h
  exact h

private theorem sum_sq {a : R} (ha : a ≠ 0) (b : R) : a*a + r d*(b*b) ≠ 0 := by
  obtain ⟨u,hu⟩ := unit ha
  exact fun e => denominator_r (b*u) (normalize b (r d) hu e)

private theorem diff_sq {a : R} (ha : a ≠ 0) (b : R) : a*a - r d*(b*b) ≠ 0 := by
  have m := congrArg r (show mul SignatureInput.sqrtM1 SignatureInput.sqrtM1 = prime-1 by decide)
  rw [red_prod,show r (prime-1) = -1 by decide] at m
  rw [rotate _ _ _ m]
  exact sum_sq ha _

/-- A zero output Z forces one of two sums or differences of squares
to vanish. The nonsquare test excludes both when the input Zs are nonzero. -/
private theorem factorized {A : Type} [Lean.Grind.CommRing A]
    (x y z t u v w s c : A) (p : y*y - x*x = z*z + c*(t*t)) (l : x*y = z*t)
    (q : v*v - u*u = w*w + c*(s*s)) (m : u*v = w*s) :
    4*((z*w)*(z*w) - c*((y*u)*(y*u))) * ((z*w)*(z*w) + c*((x*u)*(x*u))) =
      z*z*(w*w - c*(u*u))*((2*z*w-2*c*(t*s))*(2*z*w+2*c*(t*s))) := by
  grind

private theorem both {x y z t u v w s : R} (hz : z ≠ 0) (hw : w ≠ 0)
    (p : y*y - x*x = z*z + r d*(t*t)) (l : x*y = z*t)
    (q : v*v - u*u = w*w + r d*(s*s)) (m : u*v = w*s) :
    (2*z*w-2*r d*(t*s))*(2*z*w+2*r d*(t*s)) ≠ 0 := by
  have nz := product hz hw
  have eq := factorized _ _ _ _ _ _ _ _ _ p l q m
  intro e
  rw [e,Lean.Grind.Semiring.mul_zero] at eq
  exact product (product (by decide : (4 : R) ≠ 0) (diff_sq nz (y*u))) (sum_sq nz (x*u)) eq

/-- Finite points have a nonzero projective denominator. -/
def FinitePoint (p : Point) := Coordinates p ∧ p.z ≠ 0

private theorem nz {p : Point} (h : FinitePoint p) : r p.z ≠ 0 := by
  apply residue_nonzero
  rw [Nat.mod_eq_of_lt h.1.1.2.2.1]
  exact h.2

theorem add_finite (p q : Point) (hp : FinitePoint p) (hq : FinitePoint q) :
    FinitePoint (SignatureInput.add p q) := by
  refine ⟨GroupCurve.add_coordinates _ _ hp.1 hq.1,?_⟩
  have l := (GroupCurve.relation p).mp hp.1.2
  have m := (GroupCurve.relation q).mp hq.1.2
  intro bad
  apply both (nz hp) (nz hq) l.1 l.2 m.1 m.2
  rw [← GroupCurve.add_z,bad]
  rfl

theorem stretch_finite (k : Nat) (p : Point) (hk : k%prime ≠ 0) (hp : FinitePoint p) :
    FinitePoint (GroupDouble.stretch k p) := by
  refine ⟨⟨GroupCurve.stretch_canonical _ _,GroupCurve.stretch_relations _ _ hp.1.2⟩,?_⟩
  change mul k p.z ≠ 0
  intro eq
  apply product (residue_nonzero hk) (nz hp)
  rw [← red_prod,eq]
  rfl

theorem decoded_finite {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    FinitePoint p ∧ FinitePoint (opposite p) := by
  have z : p.z = 1 := congrArg Point.z (AffineArgs.decoded ok).2.2
  have h : p.z ≠ 0 := by rw [z]; decide
  exact ⟨⟨(decoded ok).1,h⟩,(decoded ok).2,h⟩

theorem bits_finite (n s : Nat) (p a : Point) (hp : FinitePoint p) (ha : FinitePoint a) :
    FinitePoint (SignatureInput.scaleBits n s p a) := by
  induction n generalizing s p a with
  | zero => exact ha
  | succ n ih =>
    rw [SignatureInput.scaleBits]
    apply ih _ _ _ (add_finite _ _ hp hp)
    split
    · exact add_finite _ _ ha hp
    · exact ha

theorem scale_finite (s : Nat) (p : Point) (hp : FinitePoint p) :
    FinitePoint (SignatureInput.scale s p) :=
  bits_finite _ _ _ _ hp ⟨GroupCurve.neutral,by decide⟩

theorem equation_finite {key : Bytes} {p : Point} (ok : decodePoint key = some p) (k s : Nat) :
    FinitePoint (SignatureInput.add (SignatureInput.scale k (opposite p))
      (SignatureInput.scale s SignatureInput.basePoint)) :=
  add_finite _ _ (scale_finite _ _ (decoded_finite ok).2)
    (scale_finite _ _ ⟨GroupCurve.base,by decide⟩)

def Checked : Prop :=
  (∀ y, (mul d (square y)+1)%prime ≠ 0) ∧
  (∀ p q, FinitePoint p → FinitePoint q → FinitePoint (SignatureInput.add p q)) ∧
  (∀ k p, k%prime ≠ 0 → FinitePoint p → FinitePoint (GroupDouble.stretch k p)) ∧
  (∀ s p, FinitePoint p → FinitePoint (SignatureInput.scale s p)) ∧
  ∀ key p, decodePoint key = some p → FinitePoint p ∧ FinitePoint (opposite p) ∧
    ∀ k s, FinitePoint (SignatureInput.add (SignatureInput.scale k (opposite p))
      (SignatureInput.scale s SignatureInput.basePoint))

theorem checked : Checked :=
  ⟨denominator,add_finite,stretch_finite,scale_finite,
    fun _ _ ok => ⟨(decoded_finite ok).1,(decoded_finite ok).2,equation_finite ok⟩⟩

end Fastpq.Security.GroupDecoded
