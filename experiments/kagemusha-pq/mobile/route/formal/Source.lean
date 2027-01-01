import Std

/-!
Integer identities for a fixed SHA-384 input. These check the local arithmetic
and count the compression calls. They make no assumption on hash security.
-/
namespace Route.Source

abbrev base : Nat := 16777216
abbrev word : Nat := 18446744073709551616
abbrev prime : Nat := 18446744069414584321

theorem canonical (lo hi : Nat) (a : lo < 4294967296) (b : hi < 4294967296) :
    lo + 4294967296 * hi < prime ↔ (hi = 4294967295 → lo = 0) := by
  unfold prime
  omega

theorem split_unique (x y : Nat) (hx : x < prime) (hy : y < prime)
    (eq : x % prime = y % prime) : x = y := by
  rw [Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy] at eq
  exact eq

def parity (a b : Int) := a+b-2*a*b
def choose (a b c : Int) := c+a*(b-c)
def maj (a b c : Int) := a*b+parity a b*c

theorem modes (x y z : Bool) :
    parity (parity x.toNat y.toNat) z.toNat = ((x ^^ y) ^^ z).toNat ∧
    choose x.toNat y.toNat z.toNat = (if x then y else z).toNat ∧
    maj x.toNat y.toNat z.toNat = ((x && y) || (x && z) || (y && z)).toNat := by
  cases x <;> cases y <;> cases z <;> decide

/-- Two six-bit integers are combined before joining chunks. -/
theorem sigma (a b c d : Nat) (ha : a ≤ 126) (hb : b ≤ 126)
    (hc : c ≤ 126) (hd : d ≤ 126) :
    a+64*(b+64*(c+64*d)) ≤ 2*(base-1) := by
  unfold base
  omega

/-- Integer bounds for a 24-bit slice, including the complement case.
    Inputs to each following slice get a three-bit carry. -/
theorem carry (s w x y c k : Nat) (hs : s ≤ 2*(base-1)) (hw : w < base)
    (hx : x < base) (hy : y < base) (hc : c < 8) (hk : k < base) :
    s+w+x+y+c+k < 8*base ∧
    s+w+x+c+(base-1-y) < 8*base ∧ 8*base < prime := by
  unfold base prime at *
  omega

theorem carry_exact (sum low high : Nat) (hs : sum < 8*base)
    (hl : low < base) (hh : high < 8)
    (eq : sum % prime = (low + base*high) % prime) :
    low = sum % base ∧ high = sum / base := by
  have he := split_unique _ _ (by unfold base prime at *; omega)
      (by unfold base prime at *; omega) eq
  unfold base at *
  omega

/-- The top eight bits and carry out of the third limb are discarded. -/
theorem repack (a b c u v w h i j : Nat)
    (ha : a = u + base*h)
    (hb : b + h = v + base*i)
    (hc : c + i = w + base*j) :
    (a+base*b+base*base*c) % word =
      (u+base*v+base*base*(w%65536)) % word := by
  unfold base word at *
  omega

/-- Subtracting D via its 64-bit complement and a low carry of one
    exactly cancels D from the preceding E update. -/
theorem update (d e t s : Nat) (hd : d < word) (he : e = (d+t)%word) :
    (e + s + (word-1-d) + 1)%word = (t+s)%word := by
  unfold word at *
  omega

/-- 64 schedule additions and 160 round additions need 11 sigma
    gates and 3 limb gates each. Eight final additions only need limbs. -/
def gatesPerBlock := (64 + 2*80)*(11+3) + 8*3

def blocks (bytes : Nat) := (bytes+17+127)/128

theorem count :
    blocks (15+16*8) = 2 ∧ gatesPerBlock = 3160 ∧
    blocks (21+21+32+8+8*1048576) = 65537 ∧
    blocks (20+32+8+2*16*1048576) = 262145 ∧
    blocks (10+21*8) = 2 ∧ blocks (10+48+28*8) = 3 ∧
    2*(65537+262145+2*(2+3))*gatesPerBlock = 2071013440 := by decide
end Route.Source
#print axioms Route.Source.canonical
#print axioms Route.Source.split_unique
#print axioms Route.Source.modes
#print axioms Route.Source.sigma
#print axioms Route.Source.carry
#print axioms Route.Source.carry_exact
#print axioms Route.Source.repack
#print axioms Route.Source.update
#print axioms Route.Source.count
