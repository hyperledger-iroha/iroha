import Fastpq.QuerySampler

/-! Word-level refinement of the CPU Goldilocks scalar operations used in FASTPQ. -/

-- Rust: crates/fastpq_prover/src/field.rs::const GOLDILOCKS_MODULUS_V1:
-- Rust: crates/fastpq_prover/src/field.rs::const EPSILON_V1:
-- Rust: crates/fastpq_prover/src/field.rs::fn add_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn sub_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn mul_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn add_canonical(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn sub_canonical(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn reduce_base(value:
-- Rust: crates/fastpq_prover/src/field.rs::fn reduce_wide(value:

namespace Fastpq.Field

open Fastpq.QuerySampler (modulus)

abbrev word := 18446744073709551616
private abbrev halfWord := 4294967296
private abbrev epsilon := 4294967295
private abbrev prime := 18446744069414584321

local macro "word_omega" : tactic =>
  `(tactic| ((try simp only [word, halfWord, epsilon, prime, Nat.reduceMul, Nat.reduceAdd] at *) <;> omega))

/-- The constants used by the word algorithms agree with the verifier modulus. -/
theorem modulus_eq : modulus = prime := by decide

/-- The operations return the natural representative of the wrapped u64 result. -/
def wrappingAdd (a b : Nat) := (a + b) % word
def wrappingSub (a b : Nat) := (a + word - b) % word

private theorem mod_once {n m : Nat} (lo : m ≤ n) (hi : n < m+m) : n%m = n-m := by
  rw [Nat.mod_eq_sub_mod lo, Nat.mod_eq_of_lt (by word_omega)]

theorem wrappingSub_eq (a b : Nat) (ha : a < word) (hb : b < word) :
    wrappingSub a b = if a < b then a + word - b else a - b := by
  unfold wrappingSub
  split
  · exact Nat.mod_eq_of_lt (by word_omega)
  · rw [mod_once (by word_omega) (by word_omega)]
    word_omega

theorem wrappingAdd_eq (a b : Nat) (ha : a < word) (hb : b < word) :
    wrappingAdd a b = if word ≤ a + b then a + b - word else a + b := by
  unfold wrappingAdd
  split
  · exact mod_once (by word_omega) (by word_omega)
  · exact Nat.mod_eq_of_lt (by word_omega)

def reduceBase (x : Nat) := if prime ≤ x then x - prime else x

theorem reduce_base_correct {x : Nat} (hx : x < word) : reduceBase x = x % modulus := by
  change (if prime ≤ x then x - prime else x) = x % prime
  split
  · exact (mod_once (by assumption) (by word_omega)).symm
  · exact (Nat.mod_eq_of_lt (by omega)).symm

def addCanonical (a b : Nat) :=
  let sum := wrappingAdd a b
  if word ≤ a + b ∨ prime ≤ sum then wrappingSub sum prime else sum

def subCanonical (a b : Nat) :=
  let diff := wrappingSub a b
  if a < b then wrappingAdd diff prime else diff

theorem add_canonical_correct {a b : Nat} (ha : a < modulus) (hb : b < modulus) :
    addCanonical a b = (a+b) % modulus := by
  change a < prime at ha
  change b < prime at hb
  change addCanonical a b = (a+b) % prime
  have hs : wrappingAdd a b < word := Nat.mod_lt _ (by decide)
  simp only [addCanonical]
  rw [wrappingSub_eq _ _ hs (by decide), wrappingAdd_eq _ _ (by word_omega) (by word_omega)]
  by_cases h : prime ≤ a+b
  · rw [mod_once h (by word_omega)]
    split <;> split <;> (try simp_all) <;> (try split) <;> word_omega
  · rw [Nat.mod_eq_of_lt (by word_omega : a+b < prime)]
    split <;> split <;> (try simp_all) <;> (try split) <;> word_omega

theorem sub_canonical_correct {a b : Nat} (ha : a < modulus) (hb : b < modulus) :
    subCanonical a b = (a + modulus - b) % modulus := by
  change a < prime at ha
  change b < prime at hb
  change subCanonical a b = (a + prime - b) % prime
  have hd : wrappingSub a b < word := Nat.mod_lt _ (by decide)
  simp only [subCanonical]
  rw [wrappingAdd_eq _ _ hd (by decide), wrappingSub_eq _ _ (by word_omega) (by word_omega)]
  by_cases lt : a < b
  · simp only [if_pos lt, Nat.mod_eq_of_lt (by word_omega : a+prime-b < prime)]
    split <;> word_omega
  · simp only [if_neg lt, mod_once (by word_omega : prime ≤ a+prime-b) (by word_omega)]
    word_omega

private def subtractHigh (low highHigh : Nat) :=
  let diff := wrappingSub low highHigh
  if low < highHigh then wrappingSub diff epsilon else diff

private def addHigh (folded highLow : Nat) :=
  let term := highLow * epsilon
  let sum := wrappingAdd folded term
  if word ≤ folded + term then wrappingAdd sum epsilon else sum

/-- Decompose the u128 input into low 64 bits and two high 32-bit limbs. -/
def reduceWide (value : Nat) :=
  let low := value % word
  let high := value / word
  reduceBase (addHigh (subtractHigh low (high / halfWord)) (high % halfWord))

private theorem subtract_high_eq {low b : Nat} (hl : low < word) (hb : b < halfWord) :
    subtractHigh low b = low + (if low < b then prime else 0) - b := by
  have hd : wrappingSub low b < word := Nat.mod_lt _ (by decide)
  simp only [subtractHigh]
  rw [wrappingSub_eq _ _ hd (by decide), wrappingSub_eq _ _ hl (by word_omega)]
  split <;> (try simp_all) <;> (try split) <;> word_omega

private theorem add_high_eq {folded a : Nat} (hf : folded < word) (ha : a < halfWord) :
    addHigh folded a = folded + a*epsilon -
      (if word ≤ folded + a*epsilon then prime else 0) := by
  have hs : wrappingAdd folded (a*epsilon) < word := Nat.mod_lt _ (by decide)
  simp only [addHigh]
  rw [wrappingAdd_eq _ _ hs (by decide), wrappingAdd_eq _ _ hf (by word_omega)]
  split <;> (try simp_all) <;> (try split) <;> word_omega

private theorem limbs_correct {low a b : Nat} (hl : low < word) (ha : a < halfWord)
    (hb : b < halfWord) :
    reduceBase (addHigh (subtractHigh low b) a) =
      (low + word*a + (word*halfWord)*b) % prime := by
  let folded := subtractHigh low b
  have foldEq : folded = low + (if low < b then prime else 0) - b :=
    subtract_high_eq hl hb
  have hf : folded < word := by split at foldEq <;> word_omega
  have sumEq := add_high_eq hf ha
  have bound : addHigh folded a < word := by split at sumEq <;> word_omega
  change reduceBase (addHigh folded a) = _
  rw [reduce_base_correct bound, modulus_eq]
  have eq : low + word*a + (word*halfWord)*b + (if low < b then 1 else 0)*prime =
      addHigh folded a + (a + (halfWord+1)*b +
        (if word ≤ folded + a*epsilon then 1 else 0))*prime := by
    by_cases borrow : low < b <;> by_cases carry : word ≤ folded + a*epsilon <;>
      simp only [borrow, carry, if_pos, if_neg, not_false_eq_true] at foldEq sumEq ⊢ <;>
      word_omega
  simpa using (congrArg (· % prime) eq).symm

/-- The pseudo-Mersenne reduction is canonical for every representable u128. -/
theorem reduce_wide_correct (x : BitVec 128) :
    reduceWide x.toNat = x.toNat % modulus := by
  let high := x.toNat / word
  have hx : x.toNat < word*word := x.isLt
  have hhigh : high < word := (Nat.div_lt_iff_lt_mul (by decide)).mpr hx
  have lo : x.toNat % word < word := Nat.mod_lt _ (by decide)
  have ha : high % halfWord < halfWord := Nat.mod_lt _ (by decide)
  have hb : high / halfWord < halfWord := (Nat.div_lt_iff_lt_mul (by decide)).mpr hhigh
  change reduceBase (addHigh (subtractHigh _ (high / halfWord)) (high % halfWord)) = _
  rw [limbs_correct lo ha hb, modulus_eq]
  congr 1
  have h1 := Nat.mod_add_div x.toNat word
  have h2 := Nat.mod_add_div high halfWord
  change x.toNat % word + word*high = x.toNat at h1
  word_omega

def addBase (a b : BitVec 64) := addCanonical (reduceBase a.toNat) (reduceBase b.toNat)
def subBase (a b : BitVec 64) := subCanonical (reduceBase a.toNat) (reduceBase b.toNat)
def mulBase (a b : BitVec 64) := reduceWide (a.toNat * b.toNat)

theorem add_base_correct (a b : BitVec 64) :
    addBase a b = (a.toNat + b.toNat) % modulus := by
  unfold addBase
  rw [reduce_base_correct a.isLt, reduce_base_correct b.isLt,
    add_canonical_correct (Nat.mod_lt _ (by decide)) (Nat.mod_lt _ (by decide)), ← Nat.add_mod]

/-- A nonnegative representative of field subtraction, for arbitrary u64 inputs. -/
theorem sub_base_correct (a b : BitVec 64) :
    subBase a b = (a.toNat % modulus + modulus - b.toNat % modulus) % modulus := by
  unfold subBase
  rw [reduce_base_correct a.isLt, reduce_base_correct b.isLt,
    sub_canonical_correct (Nat.mod_lt _ (by decide)) (Nat.mod_lt _ (by decide))]

/-- Zero-extending two u64s before multiplication preserves their exact product in u128. -/
theorem product_fits (a b : BitVec 64) : a.toNat * b.toNat < 2^128 := by
  change a.toNat * b.toNat < word * word
  exact Nat.mul_lt_mul_of_le_of_lt (Nat.le_of_lt a.isLt) b.isLt (by decide)

theorem mul_base_correct (a b : BitVec 64) :
    mulBase a b = (a.toNat * b.toNat) % modulus :=
  reduce_wide_correct (BitVec.ofNatLT _ (product_fits a b))

end Fastpq.Field
