import Fastpq.Security.Goldilocks

/-! Concrete fields for Appendix C. The primality certificate uses only finite
rings. A square root of 7 and a square root of that root give the four
coefficients in the order used by the verifier. -/

-- Rust: crates/fastpq_prover/src/field.rs::const GOLDILOCKS_MODULUS_V1:
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:
-- Rust: crates/fastpq_prover/src/field.rs::fn add_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn sub_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn mul_base(left:
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::impl PolynomialField for GoldilocksFp4V1
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.FieldRealization
open Lean.Grind
open Fastpq.QuerySampler (modulus)
open Fastpq.FieldInverse (powerLoop)
attribute [local instance] Semiring.natCast
noncomputable section

/- The finite-ring argument must precede the construction of a field. -/
private theorem square_loop {A : Type} [CommRing A] (acc base : A) (n : Nat) :
    powerLoop (· * ·) acc base n = acc * base^n := by
  induction n using Nat.strongRecOn generalizing acc base with
  | ind n ih =>
    rw [powerLoop]
    split
    next zero => simp [zero, Semiring.pow_zero, Semiring.mul_one]
    next nz =>
      rw [ih (n/2) (by omega), CommSemiring.mul_pow, ← Semiring.pow_add]
      split
      next odd =>
        have eq : base^n = base^(n/2 + n/2) * base :=
          (congrArg (fun k => base^k) (show n = (n/2+n/2)+1 by omega)).trans
            (Semiring.pow_succ ..)
        rw [eq]
        grind only
      next even => rw [show n/2+n/2=n by omega]

private theorem pow_times {A : Type} [CommRing A] (a : A) (n m : Nat) :
    a^(n*m) = (a^n)^m := by
  induction m with
  | zero => simp [Semiring.pow_zero]
  | succ m ih => rw [Nat.mul_succ, Semiring.pow_add, ih, Semiring.pow_succ]

/-- If the half-period is −1, every return requires the full power of two. -/
private theorem no_return {A : Type} [CommRing A] (diff : (-1:A) ≠ 1)
    (x : A) (k : Nat) (half : x^(2^k) = -1) (n : Nat)
    (pos : 0 < n) (before : n < 2^(k+1)) (hit : x^n = 1) : False := by
  induction k generalizing n x with
  | zero =>
    rw [show n = 1 by omega] at hit
    exact diff (half.symm.trans hit)
  | succ k ih =>
    by_cases even : n%2 = 0
    · have sq : (x^2)^(2^k) = -1 := by
        rw [← pow_times, Nat.mul_comm, ← Nat.pow_succ, half]
      rw [Nat.pow_succ] at before
      exact ih (x^2) sq (n/2) (by omega) (by omega) (by
        rw [← pow_times, show 2*(n/2) = n by omega, hit])
    · have neg : (-1:A)^n = -1 := by
        rw [show n = 2*(n/2)+1 by omega, Semiring.pow_succ, pow_times,
          show (-1:A)^2 = 1 by grind only, Semiring.one_pow, Semiring.one_mul]
      apply diff
      rw [← neg, ← half, ← pow_times, Nat.mul_comm, pow_times, hit, Semiring.one_pow]

private theorem period_size {A : Type} [CommRing A] (diff : (-1:A) ≠ 1)
    (x : A) (k : Nat) (half : x^(2^k) = -1) (all : List A) (full : ∀ a, a ∈ all) :
    2^(k+1) ≤ all.length := by
  let n := 2^(k+1)
  have done : x^n = 1 := by
    rw [show n = 2^k*2 by rfl, pow_times,half]
    grind only
  have lt {i j : Nat} (ij : i < j) (small : j < n) (same : x^i = x^j) : False := by
    apply no_return diff x k half (i + (n-j)) (by omega) (by omega)
    rw [Semiring.pow_add, same, ← Semiring.pow_add, Nat.add_sub_of_le (by omega : j ≤ n),done]
  have bound := countInjection (ys := all) (xs := List.range n) List.nodup_range
    (fun j => x^j) (by
      intro i hi j hj same
      rcases Nat.lt_trichotomy i j with l|e|g
      · exact False.elim (lt l (List.mem_range.mp hj) same)
      · exact e
      · exact False.elim (lt g (List.mem_range.mp hi) same.symm))
    (fun _ _ => full _)
  rwa [List.length_range] at bound

private instance nonzero : NeZero modulus := ⟨by decide⟩

/-- All divisors above one support a cycle of length 2^32. -/
private theorem divisor_bound {d : Nat} (large : 1 < d) (divides : d ∣ modulus) :
    2^32 ≤ d := by
  have gt : 2 < d := by
    have ne : d ≠ 2 := fun e => (by decide : ¬2 ∣ modulus) (e ▸ divides)
    omega
  letI : NeZero d := ⟨by omega⟩
  let g := 1753635133440165772
  have cert : powerLoop (· * ·) 1 (g : Fin modulus) (2^31) = -1 := by
    unfold g
    decide +kernel
  rw [square_loop, Semiring.one_mul] at cert
  have conv (x : Nat) : ((x : Fin modulus).val : Fin d) = (x : Fin d) := by
    exact Fin.ext (Nat.mod_mod_of_dvd x divides)
  have red : (g : Fin d)^(2^31) = -1 := by
    have transfer (a n : Nat) (ha : (a:Fin modulus)^n = -1) : (a:Fin d)^n = -1 := by
      have lift : ((a^n+1 : Nat):Fin modulus) = 0 := by
        rw [Semiring.natCast_add, Semiring.natCast_pow, Semiring.natCast_one, ha,
          AddCommGroup.neg_add_cancel]
      have t := (conv (a^n+1)).symm.trans
        (congrArg (fun v : Fin modulus => (v.val : Fin d)) lift)
      rw [Semiring.natCast_add, Semiring.natCast_pow, Semiring.natCast_one] at t
      have q : (a : Fin d)^n + 1 = 0 := t
      rw [← Semiring.add_zero ((a : Fin d)^n), ← AddCommGroup.add_neg_cancel (1:Fin d),
          ← Semiring.add_assoc, q, AddCommMonoid.zero_add]
    exact transfer g _ cert
  have diff : (-1:Fin d) ≠ 1 := by
    intro h
    have h1 := AddCommGroup.neg_add_cancel (1:Fin d)
    rw [h] at h1
    have e : (2 : Fin d) = 0 := by
      rw [show (2:Fin d) = 1 + 1 from Semiring.ofNat_succ 1, h1]
    exact (by decide : (2:Nat) ≠ 0) ((IsCharP.ofNat_eq_zero_iff_of_lt d gt).mp e)
  have bound := period_size diff (g:Fin d) 31 red (List.finRange d) List.mem_finRange
  rwa [List.length_finRange] at bound

/-- Primality of the exact Rust modulus, expressed by the divisor criterion. -/
theorem goldilocks_prime {d : Nat} (divides : d ∣ modulus) : d = 1 ∨ d = modulus := by
  have pos := Nat.pos_of_dvd_of_pos divides (by decide)
  by_cases one : d = 1
  · exact .inl one
  have hd := divisor_bound (by omega : 1 < d) divides
  obtain ⟨n,e⟩ := divides
  have np : n ≠ 0 := by
    intro zero
    rw [zero, Nat.mul_zero] at e
    exact (by decide : modulus ≠ 0) e
  by_cases one' : n = 1
  · exact .inr (by rw [e,one',Nat.mul_one])
  have hn := divisor_bound (by omega : 1 < n) ⟨d, e.trans (Nat.mul_comm _ _)⟩
  have big := Nat.mul_le_mul hd hn
  rw [← e] at big
  exact False.elim ((by decide : ¬ (2^32 * 2^32 ≤ modulus)) big)

/-- Attach division to a commutative ring once the unit property is proved. -/
@[implicit_reducible] private def fieldOf {A : Type} [CommRing A] (nz : (0:A) ≠ 1)
    (unit : ∀ x : A, x ≠ 0 → ∃ y : A, x*y = 1) : Field A := by
  classical
  let f := fun x : A => if h : x = 0 then 0 else Classical.choose (unit x h)
  have mul (x : A) (h : x ≠ 0) : x*f x = 1 := by
    simp only [f,dif_neg h]
    exact Classical.choose_spec (unit x h)
  have one : f 1 = 1 := by simpa only [Semiring.one_mul] using mul 1 (Ne.symm nz)
  have zero : f 0 = 0 := by simp [f]
  have twice (x : A) : f (f x) = x := by
    by_cases h : x = 0
    · rw [h,zero,zero]
    have a := mul x h
    have b := mul (f x) (fun e => nz (by rw [e,Semiring.mul_zero] at a; exact a))
    rw [← Semiring.one_mul (f (f x)), ← a, Semiring.mul_assoc,b,Semiring.mul_one]
  let power := fun (x : A) (z : Int) => match z with
    | .ofNat n => x^n
    | .negSucc n => f (x^(n+1))
  refine {
    inv := f, div := fun a b => a*f b, zpow := ⟨power⟩
    zero_ne_one := nz, div_eq_mul_inv := fun _ _ => rfl
    inv_zero := zero, mul_inv_cancel := fun h => mul _ h
    zpow_zero := fun a => Semiring.pow_zero a
    zpow_succ := fun a n => Semiring.pow_succ a n
    zpow_neg := ?_ }
  intro a z
  change power a (-z) = f (power a z)
  cases z with
  | ofNat n =>
    cases n with
    | zero => change a^0 = f (a^0); rw [Semiring.pow_zero,one]
    | succ n => rfl
  | negSucc n => exact (twice (a^(n+1))).symm

/-- Keep ordinary integer quotient on Fin separate from division in the field. -/
def Base := Fin modulus

instance baseRing : CommRing Base := inferInstanceAs (CommRing (Fin modulus))
instance baseChar : IsCharP Base modulus := inferInstanceAs (IsCharP (Fin modulus) modulus)
instance baseEq : DecidableEq Base := inferInstanceAs (DecidableEq (Fin modulus))

def repr (x : Base) : Nat := (x : Fin modulus).val

theorem repr_lt (x : Base) : repr x < modulus := (x : Fin modulus).isLt

theorem of_repr (x : Base) : (repr x : Base) = x :=
  Fin.ext (Nat.mod_eq_of_lt (repr_lt x))

private theorem zero_base {x y : Base} (nz : x ≠ 0) (h : x*y = 0) : y = 0 := by
  have nx : repr x ≠ 0 := fun e => nz (by rw [← of_repr x,e,Semiring.natCast_zero])
  have cp : Nat.Coprime modulus (repr x) := by
    rcases goldilocks_prime (Nat.gcd_dvd_left modulus (repr x)) with one|bad
    · exact one
    · have small := Nat.gcd_le_right modulus (Nat.pos_of_ne_zero nx)
      rw [bad] at small
      exact False.elim (Nat.not_le_of_lt (repr_lt x) small)
  rw [← of_repr x, ← of_repr y, ← Semiring.natCast_mul] at h
  have d := cp.dvd_of_dvd_mul_left
    (Nat.dvd_of_mod_eq_zero ((IsCharP.natCast_eq_zero_iff modulus _).mp h))
  rw [← of_repr y, IsCharP.natCast_eq_zero_iff modulus]
  exact Nat.mod_eq_zero_of_dvd d

def baseList : List Base := (List.range modulus).map Nat.cast

theorem full_base (x : Base) : x ∈ baseList :=
  List.mem_map.mpr ⟨repr x,List.mem_range.mpr (repr_lt x),of_repr x⟩

theorem distinct_base : baseList.Nodup := by
  apply List.pairwise_map.mpr
  apply List.Pairwise.imp_of_mem _ List.nodup_range
  intro a b ha hb ne eq
  exact ne ((IsCharP.natCast_eq_iff_of_lt modulus
    (List.mem_range.mp ha) (List.mem_range.mp hb)).mp eq)

private theorem surjective {A : Type} (l : List A) (nd : l.Nodup) (all : ∀ a, a ∈ l)
    (f : A → A) (inj : ∀ a b, f a = f b → a = b) (a : A) : ∃ y, f y = a := by
  apply Classical.byContradiction
  intro none
  have unique : (a :: l.map f).Nodup := by
    refine List.nodup_cons.mpr ⟨?_,List.Pairwise.map _ ?_ nd⟩
    · intro e
      obtain ⟨y,_,ey⟩ := List.mem_map.mp e
      exact none ⟨y,ey⟩
    · exact fun b c ne eq => ne (inj b c eq)
  have crowded := countInjection (ys := l) unique id (fun _ _ _ _ eq => eq)
    (fun _ _ => all _)
  simp only [List.length_cons,List.length_map] at crowded
  exact Nat.not_succ_le_self _ crowded

instance baseField : Field Base := fieldOf (by decide) (by
  intro x nx
  have inj (a b : Base) (eq : x*a = x*b) : a = b := by
    have h : x*(a-b) = 0 := by grind only
    have := zero_base nx h
    grind only
  exact surjective baseList distinct_base full_base (x*·) inj 1)

/-- Coordinates x + y·u for u² = d. -/
structure Adj (A : Type) (d : A) where
  x : A
  y : A
  deriving DecidableEq

namespace Adj
variable {A : Type} [Field A] {d : A}
attribute [local instance] Ring.intCast

omit [Field A] in
private theorem same {a b : Adj A d} (x : a.x = b.x) (y : a.y = b.y) : a = b := by
  cases a; cases b; simp_all

instance : Add (Adj A d) := ⟨fun a b => ⟨a.x+b.x,a.y+b.y⟩⟩
instance : Mul (Adj A d) :=
  ⟨fun a b => ⟨a.x*b.x+d*(a.y*b.y), a.x*b.y+a.y*b.x⟩⟩
instance : Neg (Adj A d) := ⟨fun a => ⟨-a.x,-a.y⟩⟩
instance : Sub (Adj A d) := ⟨fun a b => a + -b⟩
instance : NatCast (Adj A d) := ⟨fun n => ⟨n,0⟩⟩
instance (n : Nat) : OfNat (Adj A d) n := ⟨(n : Adj A d)⟩
instance : IntCast (Adj A d) := ⟨fun z => ⟨z,0⟩⟩
instance : HPow (Adj A d) Nat (Adj A d) := ⟨fun a n => npowRec n a⟩

@[simp] theorem add_x (a b : Adj A d) : (a+b).x = a.x+b.x := rfl
@[simp] theorem add_y (a b : Adj A d) : (a+b).y = a.y+b.y := rfl
@[simp] theorem neg_x (a : Adj A d) : (-a).x = -a.x := rfl
@[simp] theorem neg_y (a : Adj A d) : (-a).y = -a.y := rfl
@[simp] theorem mul_x (a b : Adj A d) : (a*b).x = a.x*b.x+d*(a.y*b.y) := rfl
@[simp] theorem mul_y (a b : Adj A d) : (a*b).y = a.x*b.y+a.y*b.x := rfl
@[simp] theorem cast_x (n : Nat) : (n : Adj A d).x = (n:A) := rfl
@[simp] theorem cast_y (n : Nat) : (n : Adj A d).y = 0 := rfl
@[simp] theorem int_x (n : Int) : (n : Adj A d).x = (n:A) := rfl
@[simp] theorem int_y (n : Int) : (n : Adj A d).y = 0 := rfl
@[simp] theorem num_x (n : Nat) : (OfNat.ofNat (α := Adj A d) n).x = OfNat.ofNat n :=
  (Semiring.ofNat_eq_natCast n).symm
@[simp] theorem num_y (n : Nat) : (OfNat.ofNat (α := Adj A d) n).y = 0 := rfl

@[simp] theorem zero_x : (0:Adj A d).x = 0 := (Semiring.ofNat_eq_natCast 0).symm
@[simp] theorem zero_y : (0:Adj A d).y = 0 := rfl
@[simp] theorem one_x : (1:Adj A d).x = 1 := (Semiring.ofNat_eq_natCast 1).symm
@[simp] theorem one_y : (1:Adj A d).y = 0 := rfl

instance ring : CommRing (Adj A d) where
  nsmul := ⟨fun k a => (k:Adj A d)*a⟩
  zsmul := ⟨fun k a => (k:Adj A d)*a⟩
  add_zero := by intro a; apply same <;> simp <;> grind only
  add_comm := by intro a b; apply same <;> simp <;> grind only
  add_assoc := by intro a b c; apply same <;> simp <;> grind only
  mul_assoc := by intro a b c; apply same <;> simp <;> grind only
  mul_one := by intro a; apply same <;> simp <;> grind only
  mul_comm := by intro a b; apply same <;> simp <;> grind only
  left_distrib := by intro a b c; apply same <;> simp <;> grind only
  mul_zero := by intro a; apply same <;> simp <;> grind only
  one_mul := by intro a; apply same <;> simp <;> grind only
  right_distrib := by intro a b c; apply same <;> simp <;> grind only
  zero_mul := by intro a; apply same <;> simp <;> grind only
  pow_zero := by intros; rfl
  pow_succ := by intros; rfl
  ofNat_succ := by
    intro a
    apply same
    · simp only [num_x,add_x,one_x]
      exact Semiring.ofNat_succ a
    · simp only [num_y,add_y,one_y,Semiring.add_zero]
  neg_add_cancel := by intro a; apply same <;> simp <;> grind only
  sub_eq_add_neg := by intros; rfl
  intCast_neg := by intro i; apply same <;> simp [Ring.intCast_neg] <;> grind only
  intCast_ofNat := by intro i; apply same <;> simp [Ring.intCast_ofNat]
  neg_zsmul := by
    intro i a
    change ((-i:Int):Adj A d)*a = -((i:Adj A d)*a)
    apply same <;> simp [Ring.intCast_neg] <;> grind only
  zsmul_natCast_eq_nsmul := by
    intro n a
    change ((n:Int):Adj A d)*a = (n:Adj A d)*a
    have e : ((n:Int):Adj A d) = (n:Adj A d) := by apply same <;> simp [Ring.intCast_natCast]
    rw [e]

instance char [IsCharP A modulus] : IsCharP (Adj A d) modulus :=
  IsCharP.mk' _ _ (fun n => by
    rw [← IsCharP.ofNat_eq_zero_iff (α := A) modulus]
    constructor
    · intro h
      simpa using congrArg Adj.x h
    · intro h
      apply same <;> simp [h])

class Nonsquare (d : A) : Prop where
  ne : ∀ a : A, a*a ≠ d

instance field [Nonsquare d] : Field (Adj A d) := fieldOf
  (fun e => Field.zero_ne_one (α := A) (by simpa using congrArg Adj.x e)) (by
    intro a ne
    let n := a.x*a.x - d*(a.y*a.y)
    have nz : n ≠ 0 := by
      intro eq
      dsimp [n] at eq
      by_cases yz : a.y = 0
      · have t : a.x*a.x = 0 := by grind only
        have e := (Field.of_mul_eq_zero t).elim id id
        exact ne (same (by simpa using e) (by simpa using yz))
      · have inv := Field.mul_inv_cancel yz
        apply Nonsquare.ne (d := d) (a.x*a.y⁻¹)
        have e : a.x*a.x = d*(a.y*a.y) := by grind only
        rw [show (a.x*a.y⁻¹)*(a.x*a.y⁻¹) = (a.x*a.x)*(a.y⁻¹*a.y⁻¹) by grind only,e]
        grind only
    refine ⟨⟨a.x*n⁻¹,-(a.y*n⁻¹)⟩, ?_⟩
    have norm := Field.mul_inv_cancel nz
    dsimp [n] at *
    apply same <;> simp <;> grind only)

end Adj

/-- Both signs are nonsquares. The two numeric certificates use modular
squaring only. Fermat's identity is available now that primality is proved. -/
private theorem nonresidue (c : Base) (nz : c ≠ 0)
    (cert : powerLoop (· * ·) 1 c ((modulus-1)/2) = -1) (a : Base) : a*a ≠ c := by
  intro e
  have na : a ≠ 0 := fun h => nz (by rw [← e,h,Semiring.zero_mul])
  have fermat : a^(modulus-1) = 1 := by
    have f := FieldInverse.base_fermat (F := Base) (repr a) (by rwa [of_repr])
    rwa [of_repr] at f
  rw [square_loop, Semiring.one_mul, ← e, CommSemiring.mul_pow, ← Semiring.pow_add,
    show (modulus-1)/2 + (modulus-1)/2 = modulus-1 by decide, fermat] at cert
  exact (by decide : (1:Base) ≠ -1) cert

instance seven : Adj.Nonsquare (7:Base) where
  ne := nonresidue 7 (by decide) (by decide +kernel)

abbrev Quadratic := Adj Base 7

noncomputable def u : Quadratic := ⟨0,1⟩

/-- If (a+b·u)² = u then 2ab = 1 and (a/b)² = −7, impossible in the base. -/
instance u_nonsquare : Adj.Nonsquare u where
  ne t := by
    intro eq
    have h1 : t.x*t.x+7*(t.y*t.y) = 0 := congrArg Adj.x eq
    have h2 : t.x*t.y+t.y*t.x = 1 := congrArg Adj.y eq
    have ny : t.y ≠ 0 := by
      intro y
      rw [y,Semiring.mul_zero,Semiring.zero_mul,Semiring.add_zero] at h2
      exact Field.zero_ne_one h2
    have inv := Field.mul_inv_cancel ny
    apply nonresidue (-7) (by decide) (by decide +kernel) (t.x*t.y⁻¹)
    have e : t.x*t.x = -7*(t.y*t.y) := by grind only
    rw [show t.x*t.y⁻¹*(t.x*t.y⁻¹) = t.x*t.x*(t.y⁻¹*t.y⁻¹) by grind only,e]
    grind only

/-- The even and odd coordinate pairs represent c₀+c₂·u and c₁+c₃·u. -/
abbrev Extension := Adj Quadratic u

noncomputable def g : Extension := ⟨0,1⟩

theorem root : g^4 = 7 := by decide +kernel

noncomputable def embedding : OpeningPrivacy.Map Base Extension where
  apply a := ⟨⟨a,0⟩,0⟩
  zero := rfl
  one := rfl
  add a b := by
    apply Adj.same
    · apply Adj.same <;> simp <;> grind only
    · simp <;> grind only
  mul a b := by
    apply Adj.same
    · simp only [Adj.mul_x, Semiring.mul_zero, Semiring.add_zero]
      apply Adj.same <;> simp <;> grind only
    · simp <;> grind only

open Fastpq.FieldExtension (Coefficients evaluate)

/-- Evaluation of the CPU polynomial is exactly the coordinate permutation
that intertwines the two towers. This also covers unreduced limb inputs. -/
theorem coordinates (a b c d : Nat) :
    evaluate ⟨a,b,c,d⟩ g = (⟨⟨a,c⟩,⟨b,d⟩⟩ : Extension) := by
  have g2 : g^2 = (⟨u,0⟩:Extension) := by decide +kernel
  have g3 : g^3 = (⟨0,u⟩:Extension) := by decide +kernel
  rw [evaluate,g2,g3]
  apply Adj.same <;> apply Adj.same <;> simp [g,u] <;> grind only

noncomputable def limbs (t : Extension) : Coefficients Nat :=
  ⟨repr t.x.x,repr t.y.x,repr t.x.y,repr t.y.y⟩

theorem limbs_canonical (t : Extension) : FieldInverse.Canonical (limbs t) :=
  ⟨repr_lt _,repr_lt _,repr_lt _,repr_lt _⟩

theorem encode_limbs (t : Extension) : evaluate (limbs t) g = t := by
  simp only [limbs,coordinates,of_repr]

/-- Every extension point has a unique canonical four-word representation. -/
theorem decode_limbs (c : Coefficients Nat) (well : FieldInverse.Canonical c) :
    limbs (evaluate c g) = c := by
  have rep (a : Nat) (ha : a < modulus) : repr (a:Base) = a :=
    Nat.mod_eq_of_lt ha
  cases c
  obtain ⟨ha,hb,hc,hd⟩ := well
  rw [coordinates]
  simp only [limbs,rep _ ha,rep _ hb,rep _ hc,rep _ hd]

end
end Fastpq.Security.FieldRealization
