import Std

/-!
Integer identities for a fixed SHA-384 input. These check the local arithmetic
and count the compression calls. They make no assumption on hash security.
-/
namespace Route.Source

abbrev base : Nat := 4294967296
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

/-- Four byte-pair sums are packed without truncating their ninth bits.
    The coefficients are 1, 256, 65536 and 16777216. -/
theorem sigma (a b c d : Nat)
    (ha : a ≤ 510) (hb : b ≤ 510) (hc : c ≤ 510) (hd : d ≤ 510) :
    a + 256*(b + 256*(c + 256*d)) ≤ 2*(base-1) := by
  unfold base
  omega

/-- The packing relation with Boolean low and carry outputs. -/
def bits (x : Nat → Bool) : Nat → Nat
  | 0 => 0
  | k+1 => 2^k * (x k).toNat + bits x k

theorem bits_lt (x : Nat → Bool) (n : Nat) : bits x n < 2^n := by
  induction n with
  | zero => simp [bits]
  | succ k ih =>
    rw [bits,Nat.pow_succ,Nat.mul_two]
    cases h : x k <;> simp only [Bool.toNat_false,Bool.toNat_true,Nat.mul_zero,Nat.mul_one] <;> omega

/-- Integer bounds for both 32-bit slices, retaining all three carry bits.
    The second expression uses the complemented third word instead of k+y. -/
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

/-- The subtraction mode adds the all-ones constant first, then subtracts
    twice the third word. This local natural-number difference cannot underflow. -/
theorem minus_limb (s w x y c : Nat) (hy : y < base) :
    s+w+x+y+c+(base-1) - 2*y = s+w+x+c+(base-1-y) := by
  omega

/-- The two copies of the gate deliver exact low limbs and carries. -/
theorem bit_carry (sum : Nat) (low high : Nat → Bool) (hs : sum < 8*base)
    (eq : sum % prime = (bits low 32 + base * bits high 3) % prime) :
    bits low 32 = sum % base ∧ bits high 3 = sum / base :=
  carry_exact _ _ _ hs (bits_lt low 32) (bits_lt high 3) eq

/-- Keep both entire limbs. Only the carry out of the second is discarded. -/
theorem repack (a b u v h i : Nat) (ha : a = u + base*h)
    (hb : b + h = v + base*i) :
    (a+base*b) % word = (u+base*v) % word := by
  unfold base word at *
  omega

/-- A full two-limb addition with its high carry range-checked too.
    a includes the initial carry. b excludes the carry coming from a. -/
theorem two_limbs (a b u v h i : Nat)
    (ha : a < 8*base) (hb : b + h < 8*base)
    (hu : u < base) (hv : v < base) (hh : h < 8) (hi : i < 8)
    (ea : a % prime = (u + base*h) % prime)
    (eb : (b+h) % prime = (v + base*i) % prime) :
    (a + base*b) % word = u + base*v ∧
    h = a / base ∧ i = (b+h) / base := by
  obtain ⟨eu,eh⟩ := carry_exact a u h ha hu hh ea
  obtain ⟨ev,ei⟩ := carry_exact (b+h) v i hb hv hi eb
  unfold base word at *
  omega

theorem complement (a b : Nat) (ha : a < base) (hb : b < base) :
    (base-1-a) + base*(base-1-b) = word-1-(a + base*b) := by
  unfold base word at *
  omega

/-- Subtracting D via its 64-bit complement and a low carry of one
    exactly cancels D from the preceding E update. -/
theorem update (d e t s : Nat) (hd : d < word) (he : e = (d+t)%word) :
    (e + s + (word-1-d) + 1)%word = (t+s)%word := by
  unfold word at *
  omega

/-- Every non-feed addition needs four byte-pair gates and one limb
    gate per half. The eight feed-forward additions use just the limbs. -/
def sigmaPerWord := 2 * (32/8)
def gatesPerBlock := (64 + 2*80)*(sigmaPerWord+2) + 8*2

/-- Four byte pairs, three input words and the incoming carry occupy
    eight wires. The outputs include 32 bits, their packed value, the
    carry and its three checked bits. There is no second low output. -/
def limbWires := 8 + 32 + 1 + 1 + 3
def limbConstraints := (32 + 3) + 1 + 3

def blocks (bytes : Nat) := (bytes+17+127)/128

/-- Count only the specified custom gates. Input checks, ordinary gates,
    finalization and blinding are separate. The two long messages have
    16- and 20-byte tags, a 32-byte salt and an 8-byte length. The last
    line includes both private seals in each slot, excluding the already
    present public wrapper counted on the third line. -/
theorem count :
    7+45*8+17 = 3*128 ∧ blocks (7+45*8) = 3 ∧
    sigmaPerWord = 8 ∧ gatesPerBlock = 2256 ∧
    2*blocks (7+45*8)*gatesPerBlock = 13536 ∧
    limbWires = 45 ∧ limbWires ≤ 49 ∧ limbConstraints = 39 ∧
    blocks (16+32+8+8*1048576) = 65537 ∧
    blocks (20+32+8+2*16*1048576) = 262145 ∧
    blocks (10+21*8) = 2 ∧ blocks (10+48+28*8) = 3 ∧
    2*(65537+262145)*gatesPerBlock = 1478501184 ∧
    2*(65537+262145+2*(2+3))*gatesPerBlock = 1478546304 := by decide +kernel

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
#print axioms Route.Source.bits_lt
#print axioms Route.Source.carry
#print axioms Route.Source.carry_exact
#print axioms Route.Source.minus_limb
#print axioms Route.Source.bit_carry
#print axioms Route.Source.repack
#print axioms Route.Source.two_limbs
#print axioms Route.Source.complement
#print axioms Route.Source.update
#print axioms Route.Source.count
#print axioms Route.Source.schedules
#print axioms Route.Source.blinding
#print axioms Route.Source.fits
