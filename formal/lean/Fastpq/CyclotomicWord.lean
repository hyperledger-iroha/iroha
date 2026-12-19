import Fastpq.FieldInverse

/-! The cyclotomic FFT's width-two stage canonicalizes its inputs. Later stages
allow the even branch to occupy any word. The twiddled odd word is canonical. -/

-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn normalizing_stage(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn butterfly(even:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn stage(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn power(mut base:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn root_powers(domain:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn fft(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn ifft(values:

namespace Fastpq.CyclotomicWord
open Lean.Grind
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
abbrev Word := BitVec 64
private abbrev size := Fastpq.Field.word
private abbrev eps := 4294967295
private abbrev p := 18446744069414584321
private abbrev pack (a : Nat) : Word := BitVec.ofNat 64 a

def sumWord (even odd : Word) : Word :=
  let s := Fastpq.Field.wrappingAdd even.toNat odd.toNat
  pack (if size ≤ even.toNat + odd.toNat then Fastpq.Field.wrappingAdd s eps else s)

def diffWord (even odd : Word) : Word :=
  let d := Fastpq.Field.wrappingSub even.toNat odd.toNat
  pack (if even.toNat < odd.toNat then Fastpq.Field.wrappingSub d eps else d)

local macro "word_arith" : tactic =>
  `(tactic| (try simp only [size, Fastpq.Field.word, eps, p, Nat.reducePow] at *) <;> omega)

/-- The no-carry path can leave the prime itself as the representation of zero. -/
theorem sum_value (a b : Word) (hb : b.toNat < modulus) :
    (sumWord a b).toNat = if size ≤ a.toNat+b.toNat then a.toNat+b.toNat-p else a.toNat+b.toNat := by
  have ha : a.toNat < size := a.isLt
  change b.toNat < p at hb
  simp only [sumWord, pack, BitVec.toNat_ofNat, Fastpq.Field.wrappingAdd_eq a.toNat b.toNat a.isLt b.isLt]
  by_cases carry : size ≤ a.toNat+b.toNat
  · simp only [carry, if_true]
    have hs : a.toNat+b.toNat-size < size := by word_arith
    rw [Fastpq.Field.wrappingAdd_eq _ _ hs (by decide), if_neg (by word_arith), Nat.mod_eq_of_lt (by word_arith)]
    word_arith
  · simp only [carry, if_false, Nat.mod_eq_of_lt (Nat.lt_of_not_ge carry)]

theorem difference_value (a b : Word) (hb : b.toNat < modulus) :
    (diffWord a b).toNat = if a.toNat<b.toNat then a.toNat+p-b.toNat else a.toNat-b.toNat := by
  have ha : a.toNat < size := a.isLt
  change b.toNat < p at hb
  simp only [diffWord, pack, BitVec.toNat_ofNat, Fastpq.Field.wrappingSub_eq _ _ a.isLt b.isLt]
  by_cases borrow : a.toNat < b.toNat
  · simp only [borrow, if_true]
    have hs : a.toNat+size-b.toNat < size := by word_arith
    rw [Fastpq.Field.wrappingSub_eq _ _ hs (by decide), if_neg (by word_arith), Nat.mod_eq_of_lt (by word_arith)]
    word_arith
  · simp only [borrow, if_false, Nat.mod_eq_of_lt (by word_arith : a.toNat-b.toNat < 2^64)]

variable {K : Type u} [Field K] [IsCharP K modulus]

def view (a : Word) : K := (a.toNat : K)

private theorem prime_zero : ((p:Nat):K) = 0 :=
  (IsCharP.natCast_eq_zero_iff modulus modulus).mpr (by simp)

theorem lazy_pair (a b : Word) (hb : b.toNat < modulus) :
    view (K := K) (sumWord a b) = view a + view b ∧
    view (K := K) (diffWord a b) = view a - view b := by
  have ha := a.isLt
  change b.toNat < p at hb
  simp only [view, sum_value a b hb, difference_value a b hb]
  constructor
  · split
    · rename_i h
      have eq := congrArg (fun n : Nat => (n:K))
        (Nat.sub_add_cancel (show p ≤ a.toNat+b.toNat by word_arith))
      simpa only [Semiring.natCast_add, prime_zero, Semiring.add_zero] using eq
    · exact Semiring.natCast_add ..
  · split
    · have eq := congrArg (fun n : Nat => (n:K))
        (Nat.sub_add_cancel (show b.toNat ≤ a.toNat+p by word_arith))
      simp only [Semiring.natCast_add, prime_zero, Semiring.add_zero] at eq
      grind only
    · rename_i h
      have eq := congrArg (fun n : Nat => (n:K)) (Nat.sub_add_cancel (Nat.le_of_not_gt h))
      simp only [Semiring.natCast_add] at eq
      grind only

def mul (a b : Word) : Word := pack (Fastpq.Field.mulBase a b)

theorem mul_nat (a b : Word) : (mul a b).toNat = (a.toNat*b.toNat)%modulus := by
  rw [mul, BitVec.toNat_ofNat, Fastpq.Field.mul_base_correct]
  exact Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < modulus)) (by decide))

theorem mul_cast (a b : Word) : view (K := K) (mul a b) = view a * view b := by
  simp only [view, mul_nat, IsCharP.natCast_emod, Semiring.natCast_mul]

def first (a b : Word) : Word × Word := (pack (Fastpq.Field.addBase a b), pack (Fastpq.Field.subBase a b))

theorem first_cast (a b : Word) :
    view (K := K) (first a b).1 = view a + view b ∧ view (K := K) (first a b).2 = view a - view b := by
  have cap (n : Nat) : n%modulus < 2^64 := Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < modulus)) (by decide)
  simp only [first, pack, view, BitVec.toNat_ofNat, Fastpq.Field.add_base_correct, Fastpq.Field.sub_base_correct,
    Nat.mod_eq_of_lt (cap _), IsCharP.natCast_emod, Semiring.natCast_add, true_and]
  have hb := Nat.mod_lt b.toNat (by decide : 0 < modulus)
  have eq := congrArg (fun n : Nat => (n:K))
    (Nat.sub_add_cancel (show b.toNat%modulus ≤ a.toNat%modulus+modulus by omega))
  have p0 : ((modulus : Nat):K) = 0 := prime_zero
  simp only [Semiring.natCast_add, IsCharP.natCast_emod, p0, Semiring.add_zero] at eq
  grind only

def pair (root a b : Word) : Word × Word :=
  let t := mul b root
  (sumWord a t, diffWord a t)

theorem pair_cast (root a b : Word) :
    view (K := K) (pair root a b).1 = view a + view b * view root ∧
    view (K := K) (pair root a b).2 = view a - view b * view root := by
  have eq := lazy_pair (K := K) a (mul b root) (by rw [mul_nat]; exact Nat.mod_lt _ (by decide))
  simpa only [pair, mul_cast] using eq

omit [IsCharP K modulus] in
theorem view_one : view (1 : Word) = (1 : K) := Semiring.natCast_one

def roots (g : Word) : Nat → Word
  | 0 => 1
  | j+1 => mul (roots g j) g

theorem roots_cast (g : Word) (i : Nat) : view (K := K) (roots g i) = (view g)^i := by
  induction i with
  | zero => simp only [roots, view_one, Semiring.pow_zero]
  | succ i ih => rw [roots, mul_cast, ih, Semiring.pow_succ]

def power (g : Word) (n : Nat) : Word := FieldInverse.powerLoop mul 1 g n

theorem power_cast (g : Word) (n : Nat) : view (K := K) (power g n) = (view g)^n := by
  rw [power, FieldInverse.powerLoop_correct mul view mul_cast]
  rw [view_one, Semiring.one_mul]

theorem inverse_power (g : Word) (nonzero : view (K := K) g ≠ 0) :
    view (K := K) (power g (modulus-2)) = (view g)⁻¹ := by
  have prod : (view g : K)^(modulus-2)*view g = 1 := by
    rw [← Semiring.pow_succ, show modulus-2+1 = modulus-1 by decide]
    exact FieldInverse.base_fermat g.toNat nonzero
  rw [power_cast]
  calc
    _ = (view g)^(modulus-2)*(view g*(view g)⁻¹) := by rw [Field.mul_inv_cancel nonzero, Semiring.mul_one]
    _ = _ := by rw [← Semiring.mul_assoc, prod, Semiring.one_mul]

def canonical (a : Word) := pack (a.toNat%modulus)

theorem canonical_nat (a : Word) : (canonical a).toNat = a.toNat%modulus :=
  Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < modulus)) (by decide))

theorem canonical_cast (a : Word) : view (K := K) (canonical a) = view a := by
  simp only [view, canonical_nat, IsCharP.natCast_emod]

end Fastpq.CyclotomicWord
