import Fastpq.FixedView
import Fastpq.CompositionPolynomial

/-! Relate the coefficient producer, point verifier and algebraic masking view at
the q77 coordinates. Source trace and quotient polynomials supply their own OOD
answers, and the checked coefficient output fixes the DEEP term in the FRI input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn prepare(self, points:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:

namespace Fastpq.CompositionView
open Lean.Grind Fastpq.FixedView Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} {K : Type v} [Field B] [Field K]

/-- The non-base OOD challenge and its rotation differ from each other and from
every queried base point, for the actual encoded trace generator. -/
theorem nonsingular [IsCharP B modulus] (m : Map B K) (z : K) (ood : ¬ ∃ b, m.apply b = z) :
    let ω := (Geometry.initialRoot : B)^128
    m.apply ω*z ≠ z ∧ ∀ b : B, m.apply b ≠ z ∧ m.apply b ≠ m.apply ω*z := by
  intro ω
  have rot : ω = (0xbe5b4f4b47ee4647 : Nat) := (Geometry.initial_domain (F := B)).2.2
  have nz : ω ≠ 0 := by
    rw [rot]
    intro h
    exact (by decide : (0xbe5b4f4b47ee4647 : Nat) ≠ 0)
      ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide)).mp h)
  have n1 : ω ≠ 1 := by
    rw [rot]
    intro h
    have eq := h.trans (Semiring.natCast_one (α := B)).symm
    exact (by decide : (0xbe5b4f4b47ee4647 : Nat) ≠ 1)
      ((IsCharP.natCast_eq_iff_of_lt modulus (by decide) (by decide)).mp eq)
  have znz : z ≠ 0 := fun h => ood ⟨0, m.zero.trans h.symm⟩
  have recover := m.mul ω⁻¹ ω
  rw [Field.inv_mul_cancel nz, m.one] at recover
  constructor
  · intro eq
    have cancel := Field.inv_mul_cancel znz
    have one : m.apply ω = 1 := by grind only
    exact n1 (m.injective (one.trans m.one.symm))
  · intro b
    refine ⟨fun eq => ood ⟨b, eq⟩, ?_⟩
    intro eq
    apply ood
    exact ⟨ω⁻¹*b, by rw [m.mul, eq, ← Semiring.mul_assoc, ← recover, Semiring.one_mul]⟩

/-- The independent composition mask owns power zero. All 606 relation
components start one power later than the raw point evaluator. -/
def batched (z zNext lambda : K) : Relation K := fun x row chunks ood =>
  lambda * CompositionEvaluation.optimizedValue z zNext x lambda row ood.current ood.next
    chunks ood.quotient


/-- Source-side coefficient evidence. The two masked quotient chunks have the
producer's actual widths. The zero-pad call isolates the contribution added to
the independently sampled composition pad. -/
structure Prepared [DecidableEq K] (m : Map B K) (w : Source B K) (rotation z lambda : K) where
  trace : Pads B → Fin 301 → List K
  quotient : Pads B → QuotientPad K → List K × List K
  traceBound : ∀ r j, (trace r j).length ≤ 65698
  lowBound : ∀ r t, (quotient r t).1.length ≤ 65614
  highBound : ∀ r t, (quotient r t).2.length ≤ 65731
  traceAt : ∀ r j x, evaluate (trace r j) x = row m w.witness r x j
  chunksAt : ∀ r t x,
    (evaluate (quotient r t).1 x, evaluate (quotient r t).2 x) = chunks (w.quotient r) t x
  coefficients : ∀ r t, CompositionPolynomial.compose z (rotation*z) lambda
    (List.replicate 131072 0) (List.ofFn (trace r)) (quotient r t).1 (quotient r t).2 =
      some (List.ofFn (w.deep r t))

/-- Derive the verifier-side DEEP identity from the checked producer output.
The independent AIR obligation concerns the witness trace and its quotient
before the two-chunk randomization. -/
theorem honestOfPrepared [IsCharP B modulus] [DecidableEq K] (m : Map B K)
    (w : Source B K) (indices : List Nat) (z lambda : K) (ood : ¬ ∃ b, m.apply b = z)
    (air : Air K) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let nodes := indices.map fun i => m.apply (queryPoint i)
    Prepared m w rot z lambda →
    (∀ r x, x ∈ z :: nodes →
      (x^65536-1) * ((w.quotient r x).1 + x^65536*(w.quotient r x).2) =
        air x (row m w.witness r x) (row m w.witness r (rot*x))) →
    w.Honest m nodes rot z air (batched z (rot*z) lambda) := by
  intro rot nodes producer numerator
  refine ⟨numerator, fun r t x hx => ?_⟩
  obtain ⟨i, _, rfl⟩ := List.mem_map.mp hx
  let x := m.apply (queryPoint i)
  have geometry := nonsingular m z ood
  obtain ⟨p, produced, _, correct⟩ := CompositionPolynomial.q77_zero_complete z (rot*z) lambda
    (producer.trace r) (producer.quotient r t).1 (producer.quotient r t).2 geometry.1
    (fun j => Nat.le_trans (producer.traceBound r j) (by decide))
    (Nat.le_trans (producer.lowBound r t) (by decide))
    (Nat.le_trans (producer.highBound r t) (by decide))
  rw [producer.coefficients r t] at produced
  have same := Option.some.inj produced
  subst p
  have eval := correct x (geometry.2 (queryPoint i)).1 (geometry.2 (queryPoint i)).2
  simp only [producer.traceAt, producer.chunksAt] at eval
  simpa only [padEval, identityMap, List.map_id, Source.ood, batched] using eval


/-- The vector given to FRI in the fixed-view theorem is the entire output of
the producer with its sampled nonzero or zero mask, at every coefficient. -/
theorem maskedCoefficients [DecidableEq K] {m : Map B K} {w : Source B K}
    {rotation z lambda : K} (producer : Prepared m w rotation z lambda) (c : Coins B K) :
    CompositionPolynomial.compose z (rotation*z) lambda (List.ofFn c.composition)
      (List.ofFn (producer.trace c.trace)) (producer.quotient c.trace c.quotient).1
        (producer.quotient c.trace c.quotient).2 =
      some (List.ofFn (fun i => c.composition i + w.deep c.trace c.quotient i)) :=
  CompositionPolynomial.compose_add_mask _ _ _ _ _ _ _ _ (producer.coefficients _ _)

/-- Fixed-coin masking with the q77 producer and verifier formulas. Both sources
must realize the trace and quotient coefficient views and satisfy the shared AIR
identity. The DEEP evaluation and full composition identities are derived from
the producer's checked synthetic divisions. -/
theorem q77_fixed_view [IsCharP B modulus] [DecidableEq K] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z) (a b : Source B K) (air : Air K) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let exactQuotient := fun (w : Source B K) => ∀ r x, x ∈ z :: nodes →
      (x^65536-1) * ((w.quotient r x).1 + x^65536*(w.quotient r x).2) =
        air x (row m w.witness r x) (row m w.witness r (rot*x))
    Prepared m a rot z lambda → Prepared m b rot z lambda → exactQuotient a → exactQuotient b →
    ∃ s : Translation B K, ∀ c : Coins B K,
      s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c ∧
      ∀ {Fri : Type w} (fri : CompositionPad K → Fri),
        b.answers m (s.forward c) nodes z (rot*z) fri = a.answers m c nodes z (rot*z) fri := by
  intro rot nodes exactQuotient ca cb qa qb
  apply fixedAnswersCoupling m σ frobenius fixed period decoded z ood a b air
    (batched z (rot*z) lambda)
  · exact honestOfPrepared m a indices z lambda ood air ca qa
  · exact honestOfPrepared m b indices z lambda ood air cb qb

end Fastpq.CompositionView
