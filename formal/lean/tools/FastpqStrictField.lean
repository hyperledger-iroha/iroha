import FastpqSignatureInput

/-! Public inputs of the 64-bit Iroha strict-point parser.
Fiat Crypto 0.3.0, curve25519_64.rs uses five limbs in radix 2^51.
The terms below name word values by their unsigned integer lifts.
The range theorems justify the lifts, including the narrow final carries.
TODO: verify source extraction and the separate 32-bit limb schedule. -/

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point/field.rs::impl Fp {
namespace Fastpq.Security.StrictField
open SignatureInput (prime)
set_option maxHeartbeats 2400000
set_option maxRecDepth 8192

def B : Nat := 2^51

structure Limbs where
  a : Nat
  b : Nat
  c : Nat
  d : Nat
  e : Nat
  deriving DecidableEq, Repr

def eval (x : Limbs) := x.a + B*(x.b + B*(x.c + B*(x.d + B*x.e)))
def value (x : Limbs) := eval x % prime
def Bound (k : Nat) (x : Limbs) :=
  x.a ≤ k ∧ x.b ≤ k ∧ x.c ≤ k ∧ x.d ≤ k ∧ x.e ≤ k
def Tight := Bound B
def Loose := Bound (3*B)

theorem relax {x} (h : Tight x) : Loose x := by
  unfold Tight Bound at h
  unfold Loose Bound
  omega

/-- Word projections used both by u64 carry and u128 carry_mul. -/
theorem splitWord (x : Nat) :
    (x &&& 0x7ffffffffffff) = x % B ∧ x >>> 51 = x / B :=
  ⟨Nat.and_two_pow_sub_one_eq_mod x 51,Nat.shiftRight_eq_div_pow x 51⟩

theorem castWord (x w : Nat) (small : x < 2^w) :
    (BitVec.ofNat w x).toNat = x := by
  rw [BitVec.toNat_ofNat,Nat.mod_eq_of_lt small]

/-- The common carry chain 0,1,2,3,4,0,1. The last carry can leave
limb two equal to B, which is within Fiat's inclusive tight bound. -/
def chain (x : Limbs) : Limbs :=
  let b := x.a/B + x.b
  let c := b/B + x.c
  let d := c/B + x.d
  ⟨x.a,b,c,d,d/B+x.e⟩

def wrap (p : Limbs) := p.a%B + p.e/B*19
def tail (p : Limbs) := wrap p/B + p.b%B

def carry (x : Limbs) : Limbs :=
  let p := chain x
  ⟨wrap p%B, tail p%B, tail p/B + p.c%B, p.d%B, p.e%B⟩

def Wide (x : Limbs) := Bound (700*B*B) x ∧ x.e ≤ 45*B*B
def Fits (w : Nat) (x : Limbs) :=
  let p := chain x
  Bound (2^w-1) p ∧ Bound (2^64-1) ⟨p.a/B,p.b/B,p.c/B,p.d/B,p.e/B⟩ ∧
  p.e/B*19 < 2^64 ∧ wrap p < 2^64 ∧ tail p < 2^64 ∧ tail p/B ≤ 1 ∧ Tight (carry x)

theorem carry_exact (x : Limbs) :
    eval x = eval (carry x) + (chain x).e/B * prime := by
  simp only [carry,eval,chain,tail,wrap,B,prime]
  omega

theorem carry_value (x : Limbs) : value (carry x) = value x := by
  unfold value
  rw [carry_exact x,Nat.add_mul_mod_self_right]

theorem carry_wide {x} (h : Wide x) : Fits 128 x := by
  simp only [Wide,Bound,B] at h
  simp only [Fits,Bound,chain,wrap,tail,Tight,carry,B]
  omega

theorem carry_loose {x} (h : Loose x) : Fits 64 x ∧ wrap (chain x)/B ≤ 1 := by
  simp only [Loose,Bound,B] at h
  simp only [Fits,Bound,chain,wrap,tail,Tight,carry,B]
  omega

theorem tight_carry {x} (h : Loose x) : Tight (carry x) :=
  (carry_loose h).1.2.2.2.2.2.2

def add (x y : Limbs) : Limbs :=
  ⟨x.a+y.a,x.b+y.b,x.c+y.c,x.d+y.d,x.e+y.e⟩

def balance : Limbs :=
  ⟨0xfffffffffffda,0xffffffffffffe,0xffffffffffffe,0xffffffffffffe,0xffffffffffffe⟩

def sub (x y : Limbs) : Limbs :=
  ⟨balance.a+x.a-y.a,balance.b+x.b-y.b,balance.c+x.c-y.c,
   balance.d+x.d-y.d,balance.e+x.e-y.e⟩

def zero : Limbs := ⟨0,0,0,0,0⟩
def one : Limbs := ⟨1,0,0,0,0⟩

theorem add_safe {x y} (hx : Tight x) (hy : Tight y) :
    Loose (add x y) ∧ eval (add x y) = eval x + eval y := by
  simp only [Tight,Bound,B] at hx hy
  simp only [Loose,add,Bound,eval,B]
  omega

theorem sub_safe {x y} (hx : Tight x) (hy : Tight y) :
    Loose (sub x y) ∧ Bound (2^64-1) (add balance x) ∧
    add (sub x y) y = add balance x ∧ eval (sub x y) + eval y = 2*prime + eval x := by
  simp only [Tight,Bound,B] at hx hy
  simp only [Loose,Bound,eval,add,sub,balance,Limbs.mk.injEq,prime,B]
  omega

def plus (x y : Limbs) := carry (add x y)
def minus (x y : Limbs) := carry (sub x y)
def opp (y : Limbs) := minus zero y

theorem plus_eq {x y} (hx : Tight x) (hy : Tight y) :
    Tight (plus x y) ∧ value (plus x y) = (value x + value y)%prime := by
  obtain ⟨small,eq⟩ := add_safe hx hy
  exact ⟨tight_carry small,by rw [plus,carry_value]; unfold value; rw [eq,Nat.add_mod]⟩

theorem minus_eq {x y} (hx : Tight x) (hy : Tight y) :
    Tight (minus x y) ∧ value (minus x y) = SignatureInput.sub (value x) (value y) := by
  obtain ⟨small,_,_,eq⟩ := sub_safe hx hy
  refine ⟨tight_carry small,?_⟩
  rw [minus,carry_value]
  unfold value SignatureInput.sub
  unfold prime at *
  omega

theorem opp_eq {x} (hx : Tight x) :
    Tight (opp x) ∧ value (opp x) = SignatureInput.neg (value x) :=
  minus_eq (x := zero) (by unfold Tight zero Bound B; decide) hx

/-- Sum of the five u128 accumulators, in the generated order x26,
x32, x31, x30, x29. Every term that crossed bit 255 has factor 19. -/
def products (x y : Limbs) : Limbs :=
  ⟨x.a*y.a + (x.b*(y.e*19) + (x.c*(y.d*19) + (x.d*(y.c*19) + x.e*(y.b*19)))),
   x.a*y.b + (x.b*y.a + (x.c*(y.e*19) + (x.d*(y.d*19) + x.e*(y.c*19)))),
   x.a*y.c + (x.b*y.b + (x.c*y.a + (x.d*(y.e*19) + x.e*(y.d*19)))),
   x.a*y.d + (x.b*y.c + (x.c*y.b + (x.d*y.a + x.e*(y.e*19)))),
   x.a*y.e + (x.b*y.d + (x.c*y.c + (x.d*y.b + x.e*y.a)))⟩

def squares (x : Limbs) : Limbs :=
  let e := x.e*19
  let d := x.d*19
  ⟨x.a*x.a + (x.b*(e*2) + x.c*(d*2)),
   x.a*(x.b*2) + (x.c*(e*2) + x.d*d),
   x.a*(x.c*2) + (x.b*x.b + x.d*(e*2)),
   x.a*(x.d*2) + (x.b*(x.c*2) + x.e*e),
   x.a*(x.e*2) + (x.b*(x.d*2) + x.c*x.c)⟩

def high (x y : Limbs) :=
  x.b*y.e + x.c*y.d + x.d*y.c + x.e*y.b +
    B*(x.c*y.e + x.d*y.d + x.e*y.c +
    B*(x.d*y.e + x.e*y.d + B*(x.e*y.e)))

theorem products_exact (x y : Limbs) :
    eval x * eval y = eval (products x y) + high x y * prime := by
  simp only [eval,products,high,show B = 2251799813685248 by rfl,
    show prime = 57896044618658097711785492504343953926634992332820282019728792003956564819949 by rfl]
  grind

theorem squares_exact (x : Limbs) : squares x = products x x := by
  simp only [squares,products,Limbs.mk.injEq]
  grind

/-- Both the factor-19 and doubled factor-19 products fit u64. -/
theorem factors {x} (hx : Loose x) :
    38*x.a < 2^64 ∧ 38*x.b < 2^64 ∧ 38*x.c < 2^64 ∧ 38*x.d < 2^64 ∧ 38*x.e < 2^64 := by
  simp only [Loose,Bound,B] at hx
  omega

theorem product_bounds {x y} (hx : Loose x) (hy : Loose y) : Wide (products x y) := by
  obtain ⟨a,b,c,d,e⟩ := hx
  obtain ⟨u,v,w,j,k⟩ := hy
  simp only [Wide,Bound,products,← Nat.mul_assoc]
  have au := Nat.mul_le_mul a u
  have av := Nat.mul_le_mul a v
  have aw := Nat.mul_le_mul a w
  have aj := Nat.mul_le_mul a j
  have ak := Nat.mul_le_mul a k
  have bu := Nat.mul_le_mul b u
  have bv := Nat.mul_le_mul b v
  have bw := Nat.mul_le_mul b w
  have bj := Nat.mul_le_mul b j
  have bk := Nat.mul_le_mul b k
  have cu := Nat.mul_le_mul c u
  have cv := Nat.mul_le_mul c v
  have cw := Nat.mul_le_mul c w
  have cj := Nat.mul_le_mul c j
  have ck := Nat.mul_le_mul c k
  have du := Nat.mul_le_mul d u
  have dv := Nat.mul_le_mul d v
  have dw := Nat.mul_le_mul d w
  have dj := Nat.mul_le_mul d j
  have dk := Nat.mul_le_mul d k
  have eu := Nat.mul_le_mul e u
  have ev := Nat.mul_le_mul e v
  have ew := Nat.mul_le_mul e w
  have ej := Nat.mul_le_mul e j
  have ek := Nat.mul_le_mul e k
  unfold B at *
  omega

def times (x y : Limbs) := carry (products x y)
def sq (x : Limbs) := carry (squares x)

theorem times_eq {x y} (hx : Loose x) (hy : Loose y) :
    Tight (times x y) ∧ value (times x y) = SignatureInput.mul (value x) (value y) := by
  refine ⟨(carry_wide (product_bounds hx hy)).2.2.2.2.2.2,?_⟩
  rw [times,carry_value]
  unfold value SignatureInput.mul
  rw [← Nat.mul_mod,products_exact,Nat.add_mul_mod_self_right]

theorem sq_eq {x} (hx : Loose x) :
    Tight (sq x) ∧ value (sq x) = SignatureInput.square (value x) := by
  rw [sq,squares_exact]
  exact times_eq hx hx

end Fastpq.Security.StrictField
