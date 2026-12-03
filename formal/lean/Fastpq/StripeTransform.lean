import Fastpq.NumeratorTransform

/-! The scalar FFT used by masked trace replay. Every retained column uses
the same powers of the stripe offset. The first 162 cells incorporate the
randomizers before the transform. The remaining cells only receive the twist. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn with_shape(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn replay_selected(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn transform_twisted_column(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn fill_row(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn interpolate_numerator<
-- Rust: crates/fastpq_prover/src/backend.rs::fn add_mod(
-- Rust: crates/fastpq_prover/src/backend.rs::fn sub_mod(
-- Rust: crates/fastpq_prover/src/backend.rs::fn mul_mod(
-- Rust: crates/fastpq_prover/src/backend.rs::fn field_pow(

namespace Fastpq.StripeTransform

open Lean.Grind Fastpq.CyclotomicWord Fastpq.OpeningView
open Fastpq.QuerySampler (modulus)
open Fastpq.NumeratorReplay (twist)
open Fastpq.CompositionPolynomial (add)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast

variable {B K : Type} [Field B] [Field K]

/-- The plan derives the trace subgroup by jumping 128 positions on the DEEP domain. -/
def generator : Word := power (BitVec.ofNat 64 Geometry.initialRoot) 128

def offset (stripe : Nat) : Word :=
  mul (BitVec.ofNat 64 Geometry.initialOffset) (power (BitVec.ofNat 64 Geometry.initialRoot) stripe)

/-- The public loop stores powers 0 through N−1, then subtracts one from the
accumulator after the last multiplication. -/
def vanishing (a : Word) : Word := (first (roots a 65536) 1).2

/-- The two split slices of transform_twisted_column. The final multiplication
reads the shared power copied into this cell before the column transforms start. -/
def cell (a : Word) (cs : List Word) (mask : Fin 162 → Word) (i : Nat) : Word :=
  let c := cs[i]?.getD 0
  let m := if h : i < 162 then (first c (mul (vanishing a) (mask ⟨i,h⟩))).1 else c
  mul m (roots a i)

/-- Natural-order output of the column transform, at an admitted stripe row. -/
def column (stripe : Nat) (cs : List Word) (mask : Fin 162 → Word) : Nat → Word :=
  CyclotomicFFT.fft 16 generator (cell (offset stripe) cs mask)

private def atZero (xs : List B) (i : Nat) := xs[i]?.getD 0

private theorem add_cell (xs ys : List B) (i : Nat) :
    atZero (add xs ys) i = atZero xs i + atZero ys i := by
  induction xs generalizing ys i with
  | nil => simp [add, atZero, AddCommMonoid.zero_add]
  | cons a xs ih =>
    cases ys with
    | nil => simp [add, atZero, Semiring.add_zero]
    | cons b ys =>
      cases i with
      | zero => rfl
      | succ i => exact ih ys i

private theorem twist_cell (xs : List B) (a p : B) (i : Nat) :
    atZero (twist a p xs) i = atZero xs i * (p*a^i) := by
  induction xs generalizing p i with
  | nil => simp [twist, atZero, Semiring.zero_mul]
  | cons x xs ih =>
    cases i with
    | zero =>
      change x*p = x*(p*a^0)
      rw [Semiring.pow_zero, Semiring.mul_one]
    | succ i =>
      change atZero (twist a (p*a) xs) i = atZero xs i * (p*a^(i+1))
      rw [ih, Semiring.pow_succ]
      grind only

private def coefficients (a : B) (cs : List B) (mask : Fin 162 → B) :=
  twist a 1 (add cs ((List.ofFn mask).map ((a^65536-1)*·)))

private theorem coefficients_length (a : B) (cs : List B) (n : cs.length = 65536)
    (mask : Fin 162 → B) : (coefficients a cs mask).length = 65536 := by
  rw [coefficients, NumeratorReplay.length_twist, CompositionPolynomial.length_add,
    n, List.length_map, List.length_ofFn]
  decide

variable [IsCharP B modulus]

theorem generator_eq : view (K := B) generator = (SparsePublicTable.traceDomain B).generator := by
  rw [generator, power_cast]
  rfl

theorem offset_eq (s : Nat) :
    view (K := B) (offset s) = (Geometry.initialOffset : B) * (Geometry.initialRoot : B)^s := by
  rw [offset, mul_cast, power_cast]
  rfl

private theorem vanishing_eq (a : Word) : view (K := B) (vanishing a) = (view a)^65536 - 1 := by
  rw [vanishing, (first_cast _ _).2, roots_cast, view_one]

/-- Splitting at exactly the mask length agrees with zero-extending the mask
and adding it to the trace coefficient vector before the common twist. -/
theorem cell_eq (a : Word) (cs : List Word) (mask : Fin 162 → Word) (i : Nat) (hi : i < cs.length) :
    view (K := B) (cell a cs mask i) =
      atZero (coefficients (view a) (cs.map view) (fun j => view (mask j))) i := by
  rw [coefficients, twist_cell, add_cell, Semiring.one_mul]
  simp only [cell, atZero, List.getElem?_map, List.getElem?_eq_getElem hi,
    Option.map_some, Option.getD_some, List.getElem?_ofFn, mul_cast, roots_cast]
  by_cases low : i < 162
  · simp only [dif_pos low, Option.map_some, Option.getD_some, (first_cast _ _).1,
      mul_cast, vanishing_eq]
  · simp only [dif_neg low, Option.map_none, Option.getD_none, Semiring.add_zero]

private theorem input_list (a : Word) (cs : List Word) (extent : cs.length = 65536)
    (mask : Fin 162 → Word) :
    (List.range 65536).map (fun i => view (K := B) (cell a cs mask i)) =
      coefficients (view a) (cs.map view) (fun j => view (mask j)) := by
  have len := coefficients_length (view (K := B) a) (cs.map view)
    (by rw [List.length_map, extent]) (fun j => view (mask j))
  apply List.ext_getElem
  · rw [List.length_map, List.length_range, len]
  · intro i hi hj
    have lt : i < cs.length := by simpa [extent] using hi
    rw [List.getElem_map, List.getElem_range, cell_eq _ _ _ _ lt]
    simp only [atZero, List.getElem?_eq_getElem hj, Option.getD_some]

private theorem transform_eq (stripe : Nat) (cs : List Word) (extent : cs.length = 65536)
    (mask : Fin 162 → Word) (j : Nat) (hj : j < 65536) :
    view (K := B) (column stripe cs mask j) =
      evaluate (coefficients (view (offset stripe)) (cs.map view) (fun i => view (mask i)))
        (((Geometry.initialRoot : B)^128)^j) := by
  rw [column, CyclotomicFFT.fft_eq_dft (SparsePublicTable.traceDomain B) 16 generator rfl
      generator_eq _ j hj, RadixTransform.dft, Algebra.Terminal.total_eq_sum,
      ← input_list _ cs extent mask, Butterfly.evalSeries]
  rfl

/-- The word transform at every physical stripe and every row computes the
masked trace polynomial at that row's point on the full DEEP coset. -/
theorem column_at (stripe : Fin 128) (cs : List Word) (extent : cs.length = 65536)
    (mask : Fin 162 → Word) (j : Fin 65536) :
    let x := (Geometry.initialOffset : B) * (Geometry.initialRoot : B)^(stripe.val+128*j.val)
    view (K := B) (column stripe.val cs mask j.val) =
      evaluate (cs.map view) x + (x^65536-1) * evaluate ((List.ofFn mask).map view) x := by
  intro x
  let a := view (K := B) (offset stripe.val)
  let y := ((Geometry.initialRoot : B)^128)^j.val
  have point : x = a*y := by
    dsimp only [x,a,y]
    rw [offset_eq, Semiring.pow_add, Algebra.Terminal.powers, Semiring.mul_assoc]
  have unity : y^65536 = 1 := by
    change (((SparsePublicTable.traceDomain B).generator)^j.val)^65536 = 1
    rw [Algebra.Terminal.swapPowers, show (SparsePublicTable.traceDomain B).generator^65536 = 1
      from (SparsePublicTable.traceDomain B).order, Semiring.one_pow]
  have scale (v : List B) (c : B) : evaluate (v.map (c*·)) x = c * evaluate v x := by
    induction v with
    | nil => simp [evaluate, Semiring.mul_zero]
    | cons h t ih => simp only [List.map_cons, evaluate, ih]; grind only
  rw [transform_eq stripe.val cs extent mask j.val j.isLt, coefficients,
    NumeratorReplay.evalTwist, Semiring.one_mul, CompositionPolynomial.eval_add]
  change evaluate _ (a*y) + evaluate _ (a*y) = _
  rw [← point, scale, List.map_ofFn]
  have eq : x^65536 = a^65536 := by rw [point, CommSemiring.mul_pow, unity, Semiring.mul_one]
  rw [eq]
  rfl

/-- The physical coefficient slice and the fixed-width randomizer slice encode
the same field inputs for every retained column, including the first one. -/
structure Encodes (cs : Columns Word) (mask : Pads Word) (trace : Columns B) (r : Pads B) : Prop where
  extent : ∀ c, (cs c).length = 65536
  coefficients : ∀ c, (cs c).map view = trace c
  randomizers : ∀ c i, view (mask c i) = r c i

/-- A call to fill_row gathers one cell from each transformed column. -/
def fillRow (cs : Columns Word) (mask : Pads Word) (stripe j : Nat) (c : Fin 301) : B :=
  view (column stripe (cs c) (mask c) j)

/-- The numerator visitor selects physical stripes 0, 32, 64 and 96. -/
theorem stripe_row {cs : Columns Word} {mask : Pads Word} {trace : Columns B} {r : Pads B}
    (encoded : Encodes cs mask trace r) (s : Fin 4) (j : Nat) (hj : j < 65536) :
    fillRow cs mask (32*s.val) j = NumeratorReplay.stripeRow trace r s.val j := by
  have offsetAt : view (K := B) (offset (32*s.val)) = NumeratorDomain.point s.val := by
    rw [offset_eq, NumeratorDomain.point, Algebra.Terminal.powers]
  funext c
  rw [fillRow, transform_eq _ _ (encoded.extent c) _ _ hj, offsetAt, encoded.coefficients,
    funext (encoded.randomizers c)]
  rfl

/-- The same physical stripe supplies both rows of the transition. At row
65,535 the successor comes from cell zero of that stripe. -/
def sample (m : OpeningPrivacy.Map B K) (ledger : AirEvaluator.Ledger)
    (statement : AirEvaluator.Statement) (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B)
    (cs : Columns Word) (mask : Pads Word) (i : Nat) : K :=
  let stripe := 32*(i%4)
  let j := i/4
  AirEvaluator.mixBase m (List.ofFn alpha) (AirEvaluator.residues ledger statement (fixed i)
    (fillRow cs mask stripe j) (fillRow cs mask stripe ((j+1)%65536)))

theorem sample_eq (m : OpeningPrivacy.Map B K) (ledger : AirEvaluator.Ledger)
    (statement : AirEvaluator.Statement) (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B)
    {cs : Columns Word} {mask : Pads Word} {trace : Columns B} {r : Pads B}
    (encoded : Encodes cs mask trace r) (i : Nat) (hi : i < 262144) :
    sample m ledger statement alpha fixed cs mask i =
      AirNumerator.samples m ledger statement alpha fixed trace r i := by
  let s : Fin 4 := ⟨i%4, by omega⟩
  have cur := stripe_row encoded s (i/4) (by omega)
  have next := stripe_row encoded s ((i/4+1)%65536) (by omega)
  dsimp only [s] at cur next
  simp only [sample, AirNumerator.samples, cur, next]

/-- The forward word FFTs, compiled scalar AIR and four inverse word FFTs agree
with the original witness at every field point. The intermediate quartic buffer
encodes the mixed values computed on the actual transformed rows. -/
theorem witness_numerator [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
    (m : OpeningPrivacy.Map B K) (d : FixedAirInputs.PublicData K)
    (w : FixedAirInputs.Witness m d) (r : Pads B) (z : K) (root : z^4 = 7)
    (cs : Columns Word) (mask : Pads Word) (encoded : Encodes cs mask w.trace r)
    (v : Nat → QuarticTransform.Words) (mixed : ∀ i < 262144, QuarticTransform.read z (v i) =
      sample m d.ledger d.statement d.alphas d.prover cs mask i) :
    let output := QuarticTransform.interpolateLanes 18 NumeratorTransform.generator
      NumeratorTransform.inverseOffset v
    (∀ i, 196803 ≤ i → i < 262144 → output i = QuarticTransform.zero) ∧
      ∀ x, evaluate ((List.range 262144).map (fun i => QuarticTransform.read z (output i))) x =
        d.air m x (row m w.trace r x)
          (row m w.trace r (m.apply (FixedColumnGeometry.rotation : B)*x)) :=
  NumeratorTransform.witness_numerator m d w r z root v
    (fun i hi => (mixed i hi).trans (sample_eq m _ _ _ _ encoded i hi))

end Fastpq.StripeTransform
