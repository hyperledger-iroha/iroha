import Fastpq.CyclotomicFFT
import Fastpq.FieldBasis

/-! The checked four-lane transform twists the input before the FFT and
untwists the reconstructed quartic coefficient after the inverse FFT. -/

-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::pub(super) fn evaluate(
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::pub(super) fn interpolate(
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::pub(super) fn interpolate_lanes(
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::pub(super) fn value(

namespace Fastpq.QuarticTransform

open Lean.Grind Fastpq.Algebra.Terminal
open Fastpq.FieldExtension (Coefficients)
open Fastpq.CyclotomicWord (Word)
open Fastpq.QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {K : Type} [Field K] [IsCharP K modulus]

abbrev Words := Coefficients Word

/-- Recombine the four ordered Goldilocks words at the extension basis element. -/
def read (z : K) (w : Words) : K := FieldExtension.evaluate (w.map BitVec.toNat) z

def zero : Words := ⟨0,0,0,0⟩
def one : Words := ⟨1,0,0,0⟩

/-- The field product's four canonical output coefficients as machine words. -/
def product (a b : Words) : Words := (FieldExtension.mul a b).map (BitVec.ofNat 64)

private theorem product_nat (a b : Words) :
    (product a b).map BitVec.toNat = FieldExtension.mul a b := by
  have cap (x : Nat) : x % modulus < 2^64 :=
    Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < modulus)) (by decide)
  simp only [product, FieldExtension.mul_correct, Coefficients.map, BitVec.toNat_ofNat,
    Nat.mod_eq_of_lt (cap _)]

theorem read_product (z : K) (root : z^4 = 7) (a b : Words) :
    read z (product a b) = read z a * read z b := by
  rw [read, product_nat, FieldExtension.mul_evaluate a b z root]
  rfl

omit [IsCharP K modulus] in
theorem read_zero (z : K) : read z zero = 0 := by
  have h : ((0 : Word).toNat : K) = 0 := Semiring.natCast_zero
  simp only [read, zero, Coefficients.map, FieldExtension.evaluate, h]
  grind only

omit [IsCharP K modulus] in
theorem read_one (z : K) : read z one = 1 := by
  have h : ((0 : Word).toNat : K) = 0 := Semiring.natCast_zero
  have u : ((1 : Word).toNat : K) = 1 := Semiring.natCast_one
  simp only [read, one, Coefficients.map, FieldExtension.evaluate, h, u]
  grind only

/-- Successive values of the mutable twist or untwist accumulator. -/
def twist (offset : Words) : Nat → Words
  | 0 => one
  | i+1 => product (twist offset i) offset

theorem read_twist (z : K) (root : z^4 = 7) (offset : Words) (k : Nat) :
    read z (twist offset k) = (read z offset)^k := by
  induction k with
  | zero => rw [twist, read_one, Semiring.pow_zero]
  | succ k ih => rw [twist, read_product z root, ih, Semiring.pow_succ]

/-- A coefficient overwrites one cell of every initially zeroed lane. -/
def twisted (cs : List Words) (offset : Words) (i : Nat) : Words :=
  match cs[i]? with
  | some a => product a (twist offset i)
  | none => zero

theorem past_extent (cs : List Words) (offset : Words) (i : Nat) (hi : cs.length ≤ i) :
    twisted cs offset i = zero := by simp only [twisted, List.getElem?_eq_none hi]

/-- Four independent transforms, with each output reconstructed in its source-limb order. -/
def four (transform : (Nat → Word) → Nat → Word) (values : Nat → Words) (i : Nat) : Words :=
  ⟨transform (fun j => (values j).c0) i, transform (fun j => (values j).c1) i,
   transform (fun j => (values j).c2) i, transform (fun j => (values j).c3) i⟩

private def combine (z a b c d : K) := a + b*z + c*z^2 + d*z^3

omit [IsCharP K modulus] in
private theorem linear (z : K) (n : Nat) (weight : Nat → K) (v : Nat → Words) :
    combine z
      (total n (fun j => CyclotomicWord.view (v j).c0 * weight j))
      (total n (fun j => CyclotomicWord.view (v j).c1 * weight j))
      (total n (fun j => CyclotomicWord.view (v j).c2 * weight j))
      (total n (fun j => CyclotomicWord.view (v j).c3 * weight j)) =
    total n (fun j => read z (v j) * weight j) := by
  induction n with
  | zero => simp only [total, combine]; grind only
  | succ n ih =>
    simp only [total, combine, read, FieldExtension.evaluate, Coefficients.map,
      CyclotomicWord.view] at ih ⊢
    grind only

omit [IsCharP K modulus] in
private theorem four_sum (z scale : K) (n : Nat) (weight : Nat → K)
    (transform : (Nat → Word) → Nat → Word) (i : Nat)
    (act : ∀ w, CyclotomicWord.view (transform w i) =
      scale * total n (fun j => CyclotomicWord.view (w j) * weight j))
    (v : Nat → Words) :
    read z (four transform v i) = scale * total n (fun j => read z (v j) * weight j) := by
  change combine z (CyclotomicWord.view _) (CyclotomicWord.view _) (CyclotomicWord.view _)
    (CyclotomicWord.view _) = _
  simp only [four, act]
  rw [← linear]
  simp only [combine]
  grind only

omit [IsCharP K modulus] in
private theorem total_prefix (n m : Nat) (hm : m ≤ n) (f : Nat → K)
    (zeroTail : ∀ j, m ≤ j → j < n → f j = 0) : total n f = total m f := by
  induction n with
  | zero =>
    have h : m = 0 := by omega
    rw [h]
  | succ n ih =>
    by_cases eq : m = n+1
    · rw [eq]
    · rw [total, zeroTail n (by omega) (by omega), Semiring.add_zero,
        ih (by omega) (fun j low hj => zeroTail j low (by omega))]

/-- Twisting before evaluation and leaving the tail zero evaluates the original,
unextended coefficient list at the true coset point. -/
theorem evaluate_with (d : Domain K) (z : K) (root : z^4 = 7) (off : Words)
    (cs : List Words) (extent : cs.length ≤ d.n) (i : Nat)
    (transform : (Nat → Word) → Nat → Word)
    (act : ∀ w, CyclotomicWord.view (transform w i) =
      RadixTransform.dft d.n d.generator (fun j => CyclotomicWord.view (w j)) i) :
    read z (four transform (twisted cs off) i) =
      evaluate (cs.map (read z)) (read z off * d.generator^i) := by
  let input (j : Nat) := (cs[j]?).getD zero
  have same : (List.range cs.length).map (fun j => read z (input j)) = cs.map (read z) := by
    apply List.ext_getElem
    · simp
    · intro j hj hj'
      have small : j < cs.length := by simpa using hj'
      simp [input, small]
  have law := four_sum z (1:K) d.n (fun j => (d.generator^i)^j) transform i
    (fun w => by rw [Semiring.one_mul]; exact act w) (twisted cs off)
  rw [Semiring.one_mul] at law
  rw [law, total_prefix d.n cs.length extent _ (fun j low _ => by
    rw [past_extent cs off j low, read_zero, Semiring.zero_mul]), ← same, Butterfly.evalSeries,
    ← total_eq_sum]
  apply sumCongr; intro j small
  simp only [twisted, List.getElem?_eq_getElem small, read_product z root, read_twist z root,
    input, Option.getD_some, CommSemiring.mul_pow]
  grind only

/-- Lane-major inverse transforms, transposed at index i and multiplied by the
iterated full quartic inverse offset. -/
def interpolateWith (transform : (Nat → Word) → Nat → Word) (inverse : Words)
    (v : Nat → Words) (i : Nat) : Words :=
  product (four transform v i) (twist inverse i)

theorem interpolate_with (d : Domain K) (z : K) (root : z^4 = 7) (inverse : Words)
    (v : Nat → Words) (i : Nat) (transform : (Nat → Word) → Nat → Word)
    (act : ∀ w, CyclotomicWord.view (transform w i) =
      coefficient d (fun j => CyclotomicWord.view (w j)) i) :
    read z (interpolateWith transform inverse v i) =
      coefficient d (fun j => read z (v j)) i * (read z inverse)^i := by
  rw [interpolateWith, read_product z root, read_twist z root,
    four_sum z (d.n:K)⁻¹ d.n (fun j => ((d.generator⁻¹)^i)^j) transform i act]
  rfl

/-- Bind the inverse offset to the checked quartic inversion that constructed the domain. -/
theorem read_inverse (z : K) (root : z^4 = 7) (off inverse : Words)
    (ok : FieldInverse.inverse (off.map BitVec.toNat) = some (inverse.map BitVec.toNat)) :
    read z inverse = (read z off)⁻¹ := by
  have hs := (FieldInverse.inverse_sound _ _ z root ok).2.2.2.1
  change read z off * read z inverse = 1 at hs
  have nz : read z off ≠ 0 := by
    intro eq
    rw [eq, Semiring.zero_mul] at hs
    exact Field.zero_ne_one hs
  have cancel := Field.inv_mul_cancel nz
  calc
    _ = ((read z off)⁻¹ * read z off) * read z inverse := by rw [cancel, Semiring.one_mul]
    _ = _ := by rw [Semiring.mul_assoc, hs, Semiring.mul_one]

/-- Arithmetic after transform-domain and coefficient admission. The indices used
by callers lie within the admitted buffer. -/
def evaluateLanes (bits : Nat) (g : Word) (off : Words) (cs : List Words) : Nat → Words :=
  four (CyclotomicFFT.fft bits g) (twisted cs off)

/-- The source interpolator takes an exactly sized, domain-matched lane matrix. -/
def interpolateLanes (bits : Nat) (g : Word) (inverse : Words) (v : Nat → Words) : Nat → Words :=
  interpolateWith (CyclotomicFFT.ifft bits g) inverse v

private theorem canonical_product (a b : Words) :
    FieldInverse.Canonical ((product a b).map BitVec.toNat) := by
  rw [product_nat, FieldExtension.mul_correct]
  have pos : 0 < modulus := by decide
  exact ⟨Nat.mod_lt _ pos, Nat.mod_lt _ pos, Nat.mod_lt _ pos, Nat.mod_lt _ pos⟩

private theorem zero_of_read (w : Words) (z : K) (root : z^4 = 7)
    (canonical : FieldInverse.Canonical (w.map BitVec.toNat)) (vanishes : read z w = 0) :
    w = zero := by
  have eq := FieldBasis.basisAt z root (w.map BitVec.toNat) canonical vanishes
  have pack := congrArg (fun ns : Coefficients Nat => ns.map (BitVec.ofNat 64)) eq
  simpa only [Coefficients.map, BitVec.ofNat_toNat, FieldInverse.zero, zero] using pack

/-- The final quartic product canonicalizes every output limb, so a vanishing
extension value is the literal all-zero coefficient checked by the producer. -/
theorem interpolate_zero (bits : Nat) (g : Word) (inverse : Words) (v : Nat → Words) (i : Nat)
    (z : K) (root : z^4 = 7) (vanishes : read z (interpolateLanes bits g inverse v i) = 0) :
    interpolateLanes bits g inverse v i = zero :=
  zero_of_read _ z root (canonical_product _ _) vanishes

/-- All four limbs of the independently transformed output recombine to the
original coefficient list evaluated at the quartic coset point. -/
theorem evaluate_horner (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : CyclotomicWord.view (K := K) g = d.generator) (z : K) (root : z^4 = 7)
    (off : Words) (cs : List Words) (extent : cs.length ≤ d.n) (i : Nat) (hi : i < d.n) :
    read z (evaluateLanes bits g off cs i) =
      evaluate (cs.map (read z)) (read z off * d.generator^i) :=
  evaluate_with d z root off cs extent i _ (fun w => CyclotomicFFT.fft_eq_dft d bits g size gen w i hi)

/-- The inverse offset returned by the domain constructor and the four word-level
IFFTs give the untwisted coefficient at every index. -/
theorem interpolate_coefficient (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : CyclotomicWord.view (K := K) g = d.generator) (fits : 2^bits < 2^64)
    (z : K) (root : z^4 = 7) (off inverse : Words) (origin : read z off = d.offset)
    (ok : FieldInverse.inverse (off.map BitVec.toNat) = some (inverse.map BitVec.toNat))
    (v : Nat → Words) (i : Nat) (hi : i < d.n) :
    read z (interpolateLanes bits g inverse v i) =
      coefficient d (fun j => read z (v j)) i * (d.offset⁻¹)^i := by
  rw [interpolateLanes, interpolate_with d z root inverse v i _
    (fun w => CyclotomicFFT.ifft_eq_coefficient d bits g size gen fits w i hi),
    read_inverse z root off inverse ok, origin]

/-- Full coefficient-buffer agreement with the interpolant used by the AIR proofs. -/
theorem interpolate_polynomial (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : CyclotomicWord.view (K := K) g = d.generator) (fits : 2^bits < 2^64)
    (z : K) (root : z^4 = 7) (off inverse : Words) (origin : read z off = d.offset)
    (ok : FieldInverse.inverse (off.map BitVec.toNat) = some (inverse.map BitVec.toNat))
    (v : Nat → Words) :
    (List.range d.n).map (fun i => read z (interpolateLanes bits g inverse v i)) =
      Butterfly.interpolant d (fun j => read z (v j)) := by
  apply List.map_congr_left
  intro i h
  exact interpolate_coefficient d bits g size gen fits z root off inverse origin ok v i
    (List.mem_range.mp h)

/-- Interpolation reconstructs the value at every original coset sample. -/
theorem interpolate_horner (d : Domain K) (bits : Nat) (g : Word) (size : d.n = 2^bits)
    (gen : CyclotomicWord.view (K := K) g = d.generator) (fits : 2^bits < 2^64)
    (z : K) (root : z^4 = 7) (off inverse : Words) (origin : read z off = d.offset)
    (ok : FieldInverse.inverse (off.map BitVec.toNat) = some (inverse.map BitVec.toNat))
    (v : Nat → Words) (j : Nat) (hj : j < d.n) :
    evaluate ((List.range d.n).map (fun i => read z (interpolateLanes bits g inverse v i)))
      (d.offset*d.generator^j) = read z (v j) := by
  rw [interpolate_polynomial d bits g size gen fits z root off inverse origin ok v,
    Butterfly.atNode d _ j hj]

end Fastpq.QuarticTransform
