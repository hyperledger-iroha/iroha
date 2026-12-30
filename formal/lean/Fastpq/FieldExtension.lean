import Fastpq.Field
import Fastpq.Algebra

/-! The carry-counting accumulator and the degree-four product in the CPU verifier. -/

-- Rust: crates/fastpq_prover/src/field.rs::struct WideSum
-- Rust: crates/fastpq_prover/src/field.rs::fn of(left: u64, right:
-- Rust: crates/fastpq_prover/src/field.rs::fn plus(self, left:
-- Rust: crates/fastpq_prover/src/field.rs::fn reduce(self)
-- Rust: crates/fastpq_prover/src/field.rs::fn mul(self, other:
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:

namespace Fastpq.FieldExtension

open Fastpq.QuerySampler (modulus)
open Fastpq.Field

private abbrev wide := 340282366920938463463374607431768211456
private abbrev prime := 18446744069414584321
private abbrev halfWord := 4294967296

/-- The widened product constructed by both accumulator entry points. -/
def product (a b : BitVec 64) : BitVec 128 := BitVec.ofNatLT _ (product_fits a b)

structure WideSum where
  low : BitVec 128
  wraps : Nat

def WideSum.of (term : BitVec 128) : WideSum := ⟨term, 0⟩

def WideSum.plus (s : WideSum) (term : BitVec 128) : WideSum :=
  let sum := s.low.toNat + term.toNat
  ⟨BitVec.ofNat 128 sum, s.wraps + (if wide ≤ sum then 1 else 0)⟩

def WideSum.reduce (s : WideSum) : Nat :=
  subCanonical (reduceWide s.low.toNat) (s.wraps * halfWord)

private def total (s : WideSum) := s.low.toNat + wide * s.wraps

private theorem plus_total (s : WideSum) (x : BitVec 128) :
    total (s.plus x) = total s + x.toNat := by
  have hs : s.low.toNat < wide := s.low.isLt
  have hx : x.toNat < wide := x.isLt
  change (s.low.toNat + x.toNat) % wide + wide * (s.wraps + _) = _
  change (s.low.toNat + x.toNat) % wide +
    wide*(s.wraps + (if wide ≤ s.low.toNat + x.toNat then 1 else 0)) =
    s.low.toNat + wide*s.wraps + x.toNat
  split
  · rename_i carry
    rw [Nat.mod_eq_sub_mod carry, Nat.mod_eq_of_lt (by omega)]
    simp only [Nat.mul_add, Nat.mul_one]
    omega
  · rename_i small
    rw [Nat.mod_eq_of_lt (by omega : s.low.toNat + x.toNat < wide)]
    simp only [Nat.add_zero]
    omega

private theorem plus_wraps (s : WideSum) (x : BitVec 128) :
    (s.plus x).wraps ≤ s.wraps + 1 := by
  simp only [WideSum.plus]
  split <;> omega

/-- The shifted wrap count fits a canonical u64 even for a full CPU dot-product chunk. -/
theorem reduce_correct (s : WideSum) (hw : s.wraps ≤ 65536) :
    s.reduce = total s % modulus := by
  have shift : s.wraps * halfWord < modulus := by
    change s.wraps * 4294967296 < 18446744069414584321
    omega
  rw [WideSum.reduce, reduce_wide_correct, sub_canonical_correct (Nat.mod_lt _ (by decide)) shift]
  change (s.low.toNat % prime + prime - s.wraps*halfWord) % prime = total s % prime
  have decomp := Nat.mod_add_div s.low.toNat prime
  have eq : total s + prime =
      (s.low.toNat % prime + prime - s.wraps*halfWord) +
      (s.low.toNat / prime + s.wraps*18446744078004518912)*prime := by
    simp only [total, wide, prime, halfWord] at *
    omega
  simpa using (congrArg (· % prime) eq).symm

private theorem accumulate (s : WideSum) (xs : List (BitVec 128)) :
    total (xs.foldl WideSum.plus s) = total s + (xs.map BitVec.toNat).sum ∧
    (xs.foldl WideSum.plus s).wraps ≤ s.wraps + xs.length := by
  induction xs generalizing s with
  | nil => simp only [List.foldl_nil, List.map_nil, List.sum_nil, List.length_nil, Nat.add_zero, Nat.le_refl, and_self]
  | cons x xs ih =>
    obtain ⟨ht, hw⟩ := ih (s.plus x)
    have carry := plus_wraps s x
    simp only [List.foldl_cons, List.map_cons, List.sum_cons, List.length_cons]
    constructor
    · rw [ht, plus_total, Nat.add_assoc]
    · calc
        _ ≤ (s.plus x).wraps + xs.length := hw
        _ ≤ (s.wraps + 1) + xs.length := Nat.add_le_add_right carry _
        _ = s.wraps + (xs.length + 1) := by omega

/-- The Rust of/plus/reduce chain, including the first widened product. -/
def wideDot (first : BitVec 128) (rest : List (BitVec 128)) : Nat :=
  (rest.foldl WideSum.plus (WideSum.of first)).reduce

/-- The accumulator preserves every carry and returns the canonical dot product. -/
theorem wide_dot_correct (first : BitVec 128) (rest : List (BitVec 128))
    (bound : rest.length ≤ 65535) :
    wideDot first rest = (first.toNat + (rest.map BitVec.toNat).sum) % modulus := by
  obtain ⟨ht, hw⟩ := accumulate (WideSum.of first) rest
  change (rest.foldl WideSum.plus (WideSum.of first)).wraps ≤ 0 + rest.length at hw
  have bounded : (rest.foldl WideSum.plus (WideSum.of first)).wraps ≤ 65536 := by omega
  rw [wideDot, reduce_correct _ bounded, ht]
  simp [total, WideSum.of]

structure Coefficients (α : Type u) where
  c0 : α
  c1 : α
  c2 : α
  c3 : α
  deriving DecidableEq

/-- CPU multiplication folds degrees 4, 5 and 6 through the nonresidue 7. -/
def mul (a b : Coefficients (BitVec 64)) : Coefficients Nat :=
  let high4 := wideDot (product a.c1 b.c3) [product a.c2 b.c2, product a.c3 b.c1]
  let high5 := wideDot (product a.c2 b.c3) [product a.c3 b.c2]
  let high6 := wideDot (product a.c3 b.c3) []
  let foldHigh (x : Nat) := product (BitVec.ofNat 64 x) 7
  ⟨wideDot (product a.c0 b.c0) [foldHigh high4],
   wideDot (product a.c0 b.c1) [product a.c1 b.c0, foldHigh high5],
   wideDot (product a.c0 b.c2) [product a.c1 b.c1, product a.c2 b.c0, foldHigh high6],
   wideDot (product a.c0 b.c3) [product a.c1 b.c2, product a.c2 b.c1, product a.c3 b.c0]⟩

/-- Integer coefficients of the ordinary convolution modulo X^4 − 7. -/
def polynomialProduct (a b : Coefficients Nat) : Coefficients Nat :=
  ⟨a.c0*b.c0 + (a.c1*b.c3 + a.c2*b.c2 + a.c3*b.c1)*7,
   a.c0*b.c1 + a.c1*b.c0 + (a.c2*b.c3 + a.c3*b.c2)*7,
   a.c0*b.c2 + a.c1*b.c1 + a.c2*b.c0 + (a.c3*b.c3)*7,
   a.c0*b.c3 + a.c1*b.c2 + a.c2*b.c1 + a.c3*b.c0⟩

def Coefficients.map (f : α → β) (v : Coefficients α) : Coefficients β :=
  ⟨f v.c0, f v.c1, f v.c2, f v.c3⟩

private theorem reduced_word (n : Nat) : (n % modulus) % 18446744073709551616 = n % modulus :=
  Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt _ (by decide)) (by decide))

private theorem scaled_residue (z h : Nat) :
    (z + (h % modulus)*7)%modulus = (z + h*7)%modulus := by
  rw [Nat.add_mod, Nat.mul_mod, Nat.mod_mod, ← Nat.mul_mod, ← Nat.add_mod]

/-- All four output coefficients are the canonical reduced polynomial product. -/
theorem mul_correct (a b : Coefficients (BitVec 64)) :
    mul a b = (polynomialProduct (a.map BitVec.toNat) (b.map BitVec.toNat)).map (· % modulus) := by
  simp [mul, polynomialProduct, Coefficients.map, wide_dot_correct, product, reduced_word,
    ← Nat.add_assoc, scaled_residue]

open Lean.Grind
attribute [local instance] Semiring.natCast

/-- Interpret four coefficients at a root of the extension polynomial. -/
def evaluate {F : Type u} [Field F] (a : Coefficients Nat) (z : F) : F :=
  (a.c0 : F) + (a.c1 : F)*z + (a.c2 : F)*z^2 + (a.c3 : F)*z^3

/-- Evaluation at any fourth root of 7 in a field of Goldilocks characteristic
preserves the optimized multiplication. -/
theorem mul_evaluate {F : Type u} [Field F] [IsCharP F modulus]
    (a b : Coefficients (BitVec 64)) (z : F) (root : z^4 = (7 : F)) :
    evaluate (mul a b) z =
      evaluate (a.map BitVec.toNat) z * evaluate (b.map BitVec.toNat) z := by
  rw [mul_correct]
  simp only [evaluate, polynomialProduct, Coefficients.map, IsCharP.natCast_emod,
    Semiring.natCast_add, Semiring.natCast_mul]
  have seven : ((7 : Nat) : F) = z^4 :=
    (Semiring.natCast_eq_ofNat (α := F) 7).trans root.symm
  rw [seven]
  grind only

end Fastpq.FieldExtension
