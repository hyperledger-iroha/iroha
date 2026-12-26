import Fastpq.CyclotomicWord
import Fastpq.RadixSchedule

/-! CPU transforms on power-of-two slices, including the forward singleton
early return, final canonicalization and inverse scaling. -/

-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn fft(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn ifft(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn transform(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn root_powers(domain:

namespace Fastpq.CyclotomicFFT

open Lean.Grind Fastpq.CyclotomicWord Fastpq.Algebra.Terminal
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast

def wordOps (g : Word) : RadixSchedule.Ops Word where
  first := CyclotomicWord.first
  pair j := CyclotomicWord.pair (roots g j)

def fft (bits : Nat) (g : Word) (v : Nat → Word) (i : Nat) : Word :=
  if bits = 0 then v i else canonical (RadixSchedule.run bits (wordOps g) v i)

def ifft (bits : Nat) (g : Word) (v : Nat → Word) (i : Nat) : Word :=
  mul (fft bits (power g (modulus - 2)) v i)
      (power (BitVec.ofNat 64 (2^bits)) (modulus - 2))

theorem fft_singleton (g : Word) (v : Nat → Word) : fft 0 g v 0 = v 0 := rfl

theorem ifft_singleton (g : Word) (v : Nat → Word) : ifft 0 g v 0 = canonical (v 0) := by
  have unit (n : Nat) : FieldInverse.powerLoop mul 1 1 n = 1 := by
    induction n using Nat.strongRecOn with
    | ind n ih =>
      rw [FieldInverse.powerLoop]
      split
      · rfl
      · simp only [show mul 1 1 = 1 by decide, ite_self]
        exact ih (n/2) (by omega)
  apply BitVec.eq_of_toNat_eq
  rw [ifft, fft_singleton, show power (BitVec.ofNat 64 (2^0)) (modulus - 2) = 1 from unit _,
    mul_nat, canonical_nat]
  simp

theorem fft_canonical {bits : Nat} (h : bits ≠ 0) (g : Word) (v : Nat → Word) (i : Nat) :
    (fft bits g v i).toNat < modulus := by
  simp only [fft, h, if_false, canonical_nat]
  exact Nat.mod_lt _ (by decide)

theorem ifft_canonical (bits : Nat) (g : Word) (v : Nat → Word) (i : Nat) :
    (ifft bits g v i).toNat < modulus := by
  rw [ifft, mul_nat]
  exact Nat.mod_lt _ (by decide)

variable {K : Type u} [Field K] [IsCharP K modulus]

theorem fft_eq_radix (bits : Nat) (g : Word) (v : Nat → Word) (i : Nat) (hi : i < 2^bits) :
    view (K := K) (fft bits g v i) = RadixTransform.radix bits (view g) (fun j => view (v j)) i := by
  by_cases empty : bits = 0
  · subst bits
    have : i = 0 := by simpa using hi
    subst i
    rfl
  · rw [fft, if_neg empty, canonical_cast]
    have f (a b : Word) := first_cast (K := K) a b
    have p (j : Nat) (a b : Word) := pair_cast (K := K) (roots g j) a b
    have hom := RadixSchedule.run_map bits (wordOps g) (RadixSchedule.fieldOps (view (K := K) g))
      view (fun a b => Prod.ext (f a b).1 (f a b).2)
      (fun j a b => Prod.ext (by simpa only [roots_cast] using (p j a b).1)
                             (by simpa only [roots_cast] using (p j a b).2)) v i hi
    exact hom.trans (RadixSchedule.transform_eq_radix bits _ _ _ hi)

theorem fft_eq_dft (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : view (K := K) g = d.generator) (v : Nat → Word) (i : Nat) (hi : i < d.n) :
    view (K := K) (fft bits g v i) = RadixTransform.dft d.n d.generator (fun j => view (v j)) i := by
  rw [fft_eq_radix _ _ _ _ (size ▸ hi), gen,
    RadixTransform.radix_eq_dft _ _ _ _ (size ▸ hi) (RadixTransform.domain_halfOrder d bits size), ← size]

theorem ifft_eq_coefficient (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : view (K := K) g = d.generator) (fits : 2^bits < 2^64)
    (v : Nat → Word) (i : Nat) (hi : i < d.n) :
    view (K := K) (ifft bits g v i) = coefficient d (fun j => view (v j)) i := by
  have nonzero : view (K := K) g ≠ 0 := by
    rw [gen]
    simpa only [Semiring.pow_one] using rootNonzero d 1
  have len : view (K := K) (BitVec.ofNat 64 (2^bits)) = ((2^bits : Nat) : K) := by
    simp only [view, BitVec.toNat_ofNat, Nat.mod_eq_of_lt fits]
  have lengthNonzero : view (K := K) (BitVec.ofNat 64 (2^bits)) ≠ 0 := by
    rw [len, ← size]
    exact d.inverseExists
  rw [ifft, mul_cast, inverse_power _ lengthNonzero, len, fft_eq_radix _ _ _ _ (size ▸ hi),
    inverse_power _ nonzero, gen]
  exact RadixTransform.inverse_eq_coefficient d bits size _ i hi

end Fastpq.CyclotomicFFT
