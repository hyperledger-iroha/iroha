import Fastpq.AirEvaluator
import Fastpq.ButterflyFold
import Fastpq.NumeratorReplay
import Fastpq.NumeratorResidues

/-! The q77 masked replay fills the 4N numerator coset with the weighted AIR.
The normalized inverse Fourier coefficients, after the source's coset untwist,
give the numerator consumed by exact division. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn interpolate_numerator<
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::fn interpolate_lanes(
-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::fn validate_coefficients(

namespace Fastpq.AirNumerator
open Lean.Grind Fastpq.OpeningView Fastpq.OpeningPrivacy
open Fastpq.QuerySampler (modulus)
open Fastpq.NumeratorDomain (point domain)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type} [Field B] [Field K]

private theorem mapPow (m : Map B K) (x : B) (n : Nat) : m.apply (x^n) = (m.apply x)^n := by
  induction n with
  | zero => simp only [Semiring.pow_zero, m.one]
  | succ n ih => simp only [Semiring.pow_succ, m.mul, ih]

private theorem mapNat (m : Map B K) (n : Nat) : m.apply (n:B) = (n:K) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero, m.zero]
  | succ n ih => simp only [Semiring.natCast_succ, m.add, m.one, ih]

private theorem mapSub (m : Map B K) (a b : B) : m.apply (a-b) = m.apply a - m.apply b := by
  have eq := m.add (a-b) b
  rw [show a-b+b = a by grind] at eq
  grind

private theorem mapEval (m : Map B K) (p : List B) (x : B) :
    m.apply (evaluate p x) = evaluate (p.map m.apply) (m.apply x) := by
  induction p with
  | nil => exact m.zero
  | cons a p ih => simp only [evaluate, List.map_cons, m.add, m.mul, ih]

theorem map_point (m : Map B K) (i : Nat) : m.apply (point i) = (point i : K) := by
  simp only [point, m.mul, mapPow, mapNat]

private theorem mapRow (m : Map B K) (trace : Columns B) (r : Pads B) (x : B) :
    m.apply ∘ row identityMap trace r x = row m trace r (m.apply x) := by
  funext j
  simp only [Function.comp_apply, row, traceView, padEval, identityMap, List.map_id, m.add, m.mul,
    mapSub, m.one, mapPow, mapEval]

/-- The mathematical natural-order output of the four-stripe scatter. Consecutive
rows in a stripe are four interpolation indices apart. The last row wraps locally. -/
def samples (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (trace : Columns B)
    (r : Pads B) (i : Nat) : K :=
  let s := i % 4
  let j := i / 4
  let current := NumeratorReplay.stripeRow trace r s j
  let next := NumeratorReplay.stripeRow trace r s ((j+1)%65536)
  AirEvaluator.mixBase m (List.ofFn alpha) (AirEvaluator.residues ledger statement (fixed i) current next)

/-- The cell written by a particular parallel job contains that job's
current/next replay rows and its natural-index fixed inputs. Together with
the scatter bijection, this fixes the entire sample array. -/
theorem sample_from_job (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (trace : Columns B) (r : Pads B)
    (s : Fin 4) (j : Fin 32) (k : Fin 2048) :
    let i := NumeratorDomain.globalIndex s j k / 32
    let localRow := 2048*j.val + k.val
    samples m ledger statement alpha fixed trace r i =
      AirEvaluator.mixBase m (List.ofFn alpha) (AirEvaluator.residues ledger statement (fixed i)
        (NumeratorReplay.stripeRow trace r s.val localRow)
        (NumeratorReplay.stripeRow trace r s.val ((localRow+1)%65536))) := by
  intro i localRow
  have stripe : i%4 = s.val := by dsimp [i, NumeratorDomain.globalIndex]; omega
  have offset : i/4 = localRow := by dsimp [i, localRow, NumeratorDomain.globalIndex]; omega
  simp only [samples, stripe, offset]

def compiledAir (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (publicAt : K → AirEvaluator.Inputs K) : FixedView.Air K := fun x cur next =>
  AirEvaluator.mix (List.ofFn alpha) (AirEvaluator.residues ledger statement (publicAt x) cur next)

variable [IsCharP B modulus] [IsCharP K modulus]

omit [IsCharP K modulus] in
/-- Actual base-field slots accumulated against 923 extension challenges agree
with evaluation of the same compiled graph on the embedded, correctly rotated rows. -/
theorem sample_at (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (publicAt : K → AirEvaluator.Inputs K)
    (fixedAt : ∀ i < 262144, (fixed i).map m.apply = publicAt (point i))
    (trace : Columns B) (r : Pads B) (i : Nat) (hi : i < 262144) :
    samples m ledger statement alpha fixed trace r i =
      compiledAir ledger statement alpha publicAt (point i) (row m trace r (point i))
        (row m trace r (m.apply ((Geometry.initialRoot : B)^128) * point i)) := by
  have current : i%4+4*(i/4) = i := by omega
  have next : i%4+4*((i/4+1)%65536) = (i+4)%262144 := by omega
  rw [samples, NumeratorReplay.stripeRow_at, NumeratorReplay.stripeRow_at, current, next, AirEvaluator.numerator_eq]
  simp only [compiledAir, mapRow, map_point, fixedAt i hi, NumeratorDomain.rotated_point i hi,
    m.mul, mapPow, mapNat]

/-- Each coefficient is the extension-field inverse DFT frequency times the
corresponding power of the inverse offset. The DFT models the four-lane IFFT. -/
def coefficient (v : Nat → K) (k : Nat) : K :=
  Algebra.Terminal.coefficient (domain K) v k * ((Geometry.initialOffset : K)⁻¹)^k

/-- A representative for the compiled relation of degree below the interpolation
domain size excludes aliasing away from the coset. It is independent of the
inverse-transform output and does not refer to any quotient or OOD openings. -/
def Bounded (air : FixedView.Air K) (m : Map B K) (trace : Columns B) : Prop :=
  ∀ r : Pads B, ∃ p : List K, p.length ≤ 196803 ∧ ∀ x,
    evaluate p x = air x (row m trace r x) (row m trace r (m.apply ((Geometry.initialRoot : B)^128)*x))

omit [IsCharP K modulus] in
private theorem zeroEval (n : Nat) (x : K) : evaluate (List.replicate n (0:K)) x = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => simp only [List.replicate_succ, evaluate, ih, Semiring.mul_zero, Semiring.add_zero]

omit [IsCharP K modulus] in
/-- Frequency-by-frequency recovery of a bounded representative. In particular,
padding above its degree is determined by the samples. -/
private theorem recover (d : Algebra.Terminal.Domain K) (v : Nat → K) (p : List K)
    (size : p.length ≤ d.n)
    (agree : ∀ i < d.n, v i = evaluate p (d.offset*d.generator^i)) :
    Butterfly.interpolant d v = p ++ List.replicate (d.n-p.length) 0 := by
  apply OpeningPrivacy.sameCoefficients (nodes := Butterfly.cosetNodes d) _ _
    (Butterfly.cosetDistinct d)
  · simp only [Butterfly.interpolant, List.length_map, List.length_range, List.length_append,
      List.length_replicate]
    omega
  · simp only [Butterfly.interpolant, Butterfly.cosetNodes, List.length_map, List.length_range,
      Nat.le_refl]
  · intro x hx
    obtain ⟨i, hi, rfl⟩ := List.mem_map.mp hx
    simp only [Algebra.evalAppend, zeroEval, Semiring.mul_zero, Semiring.add_zero]
    exact (Butterfly.atNode d v i (List.mem_range.mp hi)).trans (agree i (List.mem_range.mp hi))

omit [IsCharP K modulus] in
private theorem pastBound {n : Nat} (f : Nat → K) (p : List K)
    (eq : (List.range n).map f = p ++ List.replicate (n-p.length) 0)
    (k : Nat) (low : p.length ≤ k) (hi : k < n) : f k = 0 := by
  have cross := congrArg (fun a : List K => a[k]?) eq
  simp only [List.getElem?_map, List.getElem?_range hi, Option.map_some,
    List.getElem?_append_right low, List.getElem?_replicate, if_pos (show k-p.length < n-p.length by omega),
    Option.some.injEq] at cross
  exact cross

/-- The 4N inverse transform recovers the bounded compiled polynomial with its
exact high zero padding. The producer's exclusive-bound coefficient check follows. -/
theorem recovered_numerator (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (publicAt : K → AirEvaluator.Inputs K)
    (fixedAt : ∀ i < 262144, (fixed i).map m.apply = publicAt (point i))
    (trace : Columns B) (bounded : Bounded (compiledAir ledger statement alpha publicAt) m trace)
    (r : Pads B) :
    let v := samples m ledger statement alpha fixed trace r
    (∀ k, 196803 ≤ k → k < 262144 → coefficient v k = 0) ∧
    ∀ x, evaluate (Butterfly.interpolant (domain K) v) x =
      compiledAir ledger statement alpha publicAt x (row m trace r x)
        (row m trace r (m.apply ((Geometry.initialRoot : B)^128)*x)) := by
  intro v
  obtain ⟨p, deg, poly⟩ := bounded r
  have eq := recover (domain K) v p (Nat.le_trans deg (by change 196803 ≤ 262144; decide))
    (fun i hi => (sample_at m ledger statement alpha fixed publicAt fixedAt trace r i hi).trans
      (poly (point i)).symm)
  constructor
  · intro k low hi
    exact pastBound (coefficient v) p eq k (Nat.le_trans deg low) hi
  · intro x
    rw [eq, Algebra.evalAppend, zeroEval, Semiring.mul_zero, Semiring.add_zero, poly x]

/-- At every field point, the degree-trimmed residue chains used for division
evaluate to the AIR applied to the current and next masked rows. -/
theorem numerator_at (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (publicAt : K → AirEvaluator.Inputs K)
    (fixedAt : ∀ i < 262144, (fixed i).map m.apply = publicAt (point i))
    (trace : Columns B) (bounded : Bounded (compiledAir ledger statement alpha publicAt) m trace)
    (r : Pads B) (x : K) :
    Quotient.fromResidues (List.ofFn (NumeratorResidues.chain
      (coefficient (samples m ledger statement alpha fixed trace r)))) 65536 x =
      compiledAir ledger statement alpha publicAt x (row m trace r x)
        (row m trace r (m.apply ((Geometry.initialRoot : B)^128)*x)) := by
  obtain ⟨tailZero, agrees⟩ := recovered_numerator m ledger statement alpha fixed publicAt fixedAt trace bounded r
  exact (NumeratorResidues.reconstruct _ tailZero x).trans (agrees x)

/-- Evaluate the unmasked witness columns in the verifier field. -/
def unmaskedRow (m : Map B K) (trace : Columns B) (x : K) (j : Fin 301) : K :=
  evaluate ((trace j).map m.apply) x

omit [IsCharP B modulus] [IsCharP K modulus] in
private theorem rowAtRoot (m : Map B K) (trace : Columns B) (r : Pads B) (x : K)
    (root : x^65536 = 1) : row m trace r x = unmaskedRow m trace x := by
  funext j
  simp only [row, traceView, unmaskedRow, root, AddCommGroup.sub_self, Semiring.zero_mul,
    Semiring.add_zero]

/-- AIR validity on the original execution rows, before any of the trace pads
are sampled. The final row rotates back to the first. -/
def Valid (air : FixedView.Air K) (m : Map B K) (trace : Columns B) : Prop :=
  let rot := (Geometry.initialRoot : K)^128
  ∀ i < 65536, air (rot^i) (unmaskedRow m trace (rot^i)) (unmaskedRow m trace (rot*(rot^i))) = 0

/-- A valid unmasked trace and the compiled degree bound imply successful
coefficient validation and zero remainder for every choice of trace pads. -/
theorem valid_remainders (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (publicAt : K → AirEvaluator.Inputs K)
    (fixedAt : ∀ i < 262144, (fixed i).map m.apply = publicAt (point i))
    (trace : Columns B) (bounded : Bounded (compiledAir ledger statement alpha publicAt) m trace)
    (valid : Valid (compiledAir ledger statement alpha publicAt) m trace)
    (r : Pads B) (j : Fin 65536) :
    (Quotient.divide (NumeratorResidues.chain (coefficient
      (samples m ledger statement alpha fixed trace r)) j)).1 = 0 := by
  apply NumeratorResidues.vanishing_implies_zero_remainders _ _ j
  intro i hi
  let rot := (Geometry.initialRoot : K)^128
  have h : (rot^i)^65536 = 1 := NumeratorResidues.tracePointOrder i
  have hn : (rot*rot^i)^65536 = 1 := by
    rw [CommSemiring.mul_comm, ← Semiring.pow_succ]
    exact NumeratorResidues.tracePointOrder (i+1)
  rw [numerator_at m ledger statement alpha fixed publicAt fixedAt trace bounded r, mapPow, mapNat,
    rowAtRoot _ _ _ _ h, rowAtRoot _ _ _ _ hn]
  exact valid i hi

/-- Input to exact vanishing division, extracted from the full inverse-transform
array after the checked high-degree tail is omitted. -/
def divisionInput (trace : Columns B) (extent : ∀ j, (trace j).length = 65536)
    (v : Pads B → Nat → K)
    (remainder : ∀ r j, (Quotient.divide (NumeratorResidues.chain (coefficient (v r)) j)).1 = 0) :
    AirQuotientView.Inputs B K where
  trace := trace
  extent := extent
  numerator := fun r => NumeratorResidues.chain (coefficient (v r))
  remainder := remainder
  degree := fun r => NumeratorResidues.degree (coefficient (v r))

/-- Exact descending division and the N-split applied to the producer's 923-slot
samples give the same quotient identity as the compiled verifier AIR at every point. -/
theorem quotient_identity (m : Map B K) (ledger : AirEvaluator.Ledger) (statement : AirEvaluator.Statement)
    (alpha : Fin 923 → K) (fixed : Nat → AirEvaluator.Inputs B) (publicAt : K → AirEvaluator.Inputs K)
    (fixedAt : ∀ i < 262144, (fixed i).map m.apply = publicAt (point i))
    (trace : Columns B) (extent : ∀ j, (trace j).length = 65536)
    (bounded : Bounded (compiledAir ledger statement alpha publicAt) m trace)
    (valid : Valid (compiledAir ledger statement alpha publicAt) m trace)
    (r : Pads B) (x : K) :
    let u := divisionInput trace extent (samples m ledger statement alpha fixed trace)
      (valid_remainders m ledger statement alpha fixed publicAt fixedAt trace bounded valid)
    let q := MaskedCoefficients.quotientAt u.masked r x
    (x^65536-1)*(q.1+x^65536*q.2) = compiledAir ledger statement alpha publicAt x (row m trace r x)
      (row m trace r (m.apply ((Geometry.initialRoot : B)^128)*x)) := by
  intro u q
  exact (AirQuotientView.split_identity u r x).trans
    (numerator_at m ledger statement alpha fixed publicAt fixedAt trace bounded r x)

end Fastpq.AirNumerator
