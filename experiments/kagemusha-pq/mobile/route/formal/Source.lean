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

/-- A pair of eight-bit values gives a contribution of at most 510. -/
theorem byte_pair (a b : Nat) (ha : a < 256) (hb : b < 256) : a+b ≤ 510 := by
  omega

/-- The top limb uses the same bound with its third contribution zero. -/
theorem sigma (a b c : Nat) (ha : a ≤ 510) (hb : b ≤ 510) (hc : c ≤ 510) :
    a+256*(b+256*c) ≤ 2*(base-1) := by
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

/-- The selected 24, 24 and 16-bit limbs require 3, 3 and 2 byte
    gates respectively. Feed-forward sums use only the limb gates. -/
def sigmaPerWord := 24/8 + 24/8 + 16/8
def gatesPerBlock := (64 + 2*80)*(sigmaPerWord+3) + 8*3

def blocks (bytes : Nat) := (bytes+17+127)/128

theorem count :
    7+45*8+17 = 3*128 ∧ blocks (7+45*8) = 3 ∧
    sigmaPerWord = 8 ∧ gatesPerBlock = 2488 ∧
    2*blocks (7+45*8)*gatesPerBlock = 14928 ∧
    blocks (21+21+32+8+8*1048576) = 65537 ∧
    blocks (20+32+8+2*16*1048576) = 262145 ∧
    blocks (10+21*8) = 2 ∧ blocks (10+48+28*8) = 3 ∧
    2*(65537+262145)*gatesPerBlock = 1630545632 ∧
    2*(65537+262145+2*(2+3))*gatesPerBlock = 1630595392 := by decide +kernel

/-!
Row accounting for the auxiliary proof only. ConstantArityBits is
unrolled with one unit of fuel per initial degree bit. Both schedules
below have positive widths and stop before the width exceeds the
remaining degree bits. The extra width check models the builder
assertion. A passing row count is not a security estimate.
-/
def constantBits (width stop rate cap : Nat) : Nat → Nat → List Nat
  | 0, _ => []
  | fuel+1, d =>
    if stop < d ∧ cap ≤ d+rate-width ∧ width ≤ d then
      width :: constantBits width stop rate cap fuel (d-width)
    else []

def folds (width : Nat) := constantBits width 3 6 0 15 15
def arities (bits : List Nat) := bits.map fun k => (2 : Nat)^k
def foldingPoints (bits : List Nat) := ((arities bits).map fun a => a-1).sum
def finalCoeffs (bits : List Nat) := 32768 / ((arities bits).foldl (· * ·) 1)

/-- The extension degree is two. Each query accounts for one initial
    opening, the folded points, and the terminal polynomial. -/
def fri (bits : List Nat) := 22 * (1 + 2*foldingPoints bits + 2*finalCoeffs bits)
def regular (bits : List Nat) := 2 + fri bits
def zOpenings (bits : List Nat) := 2*2 + fri bits
def blindRows (bits : List Nat) := regular bits + 2*zOpenings bits

theorem schedules :
    32768 = 2^15 ∧
    folds 3 = [3,3,3,3] ∧ foldingPoints (folds 3) = 28 ∧ finalCoeffs (folds 3) = 8 ∧
    folds 4 = [4,4,4] ∧ foldingPoints (folds 4) = 45 ∧ finalCoeffs (folds 4) = 8 := by
  decide +kernel

theorem blinding :
    fri (folds 3) = 1606 ∧ regular (folds 3) = 1608 ∧ zOpenings (folds 3) = 1610 ∧
    blindRows (folds 3) = 4828 ∧
    fri (folds 4) = 2354 ∧ regular (folds 4) = 2356 ∧ zOpenings (folds 4) = 2358 ∧
    blindRows (folds 4) = 7072 ∧ blindRows (folds 4) - blindRows (folds 3) = 2244 := by
  decide +kernel

/-- The count g includes the public-input hash, input gate, lookups
    and any remaining constant gates before the builder adds blinding. -/
theorem fits (g : Nat) :
    (g + blindRows (folds 3) ≤ 32768 ↔ g ≤ 27940) ∧
    (g + blindRows (folds 4) ≤ 32768 ↔ g ≤ 25696) := by
  have n : blindRows (folds 3) = 4828 := by decide +kernel
  have o : blindRows (folds 4) = 7072 := by decide +kernel
  rw [n,o]
  omega

end Route.Source
#print axioms Route.Source.canonical
#print axioms Route.Source.split_unique
#print axioms Route.Source.modes
#print axioms Route.Source.byte_pair
#print axioms Route.Source.sigma
#print axioms Route.Source.carry
#print axioms Route.Source.carry_exact
#print axioms Route.Source.repack
#print axioms Route.Source.update
#print axioms Route.Source.count
#print axioms Route.Source.schedules
#print axioms Route.Source.blinding
#print axioms Route.Source.fits
