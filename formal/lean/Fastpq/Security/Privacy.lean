import Fastpq.FixedAirInputs

/-! Perfect simulation of the q77 algebraic disclosures for a fixed successful tape.
The simulator takes no witness. Its three independent coin arrays have exactly the
types consumed by the prover. It samples the composition polynomial directly.
Hash inputs, challenge generation and the entropy source are separate obligations. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_MASK_COEFFICIENTS:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.FixedView Fastpq.QuerySampler
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B K : Type} [Field B] [Field K]

/-- A fresh trace pad with a zero source, and pointwise division in the shared AIR.
The raw high part is zero, so the disclosed high part is the negative pad evaluation. -/
def simulatedSource (m : Map B K) (rot : K) (air : Air K) : Source B K where
  witness := fun _ => []
  quotient := fun r x =>
    let a := row m (fun _ => []) r
    (air x (a x) (a (rot*x)) / (x^65536 - 1), 0)
  deep := fun _ _ _ => 0

/-- The public simulator computes next rows internally, releases only the current
queries, and reconstructs the composition mask by subtracting the DEEP expression. -/
def simulateOpenings {V : Type} (m : Map B K) (rot z : K) (air : Air K)
    (rel : Relation K) (nodes : List K) (fri : CompositionPad K → V) (c : Coins B K) :
    Answers K V :=
  let src := simulatedSource m rot air
  let o := src.ood m c.trace c.quotient z (rot*z)
  let query := fun x =>
    let a := (src.query m c x).current
    let q := (src.query m c x).quotient
    QueryAnswers.mk a q (padEval identityMap c.composition x - rel x a q o)
  ⟨o, nodes.map query, fri c.composition⟩

theorem evalPadAdd (m : Map B K) {n : Nat} (r s : Fin n → B) (x : K) :
    padEval m (fun i => r i + s i) x = padEval m r x + padEval m s x := by
  induction n with
  | zero => simp [padEval, evaluate, Semiring.add_zero]
  | succ n ih =>
    simp only [padEval, List.ofFn_succ, List.map_cons, evaluate, m.add]
    have eq := ih (fun i => r i.succ) (fun i => s i.succ)
    simp only [padEval] at eq
    rw [eq]
    grind

private theorem undoDivision (a b : K) (nz : b ≠ 0) : b * (a/b + (b+1)*0) = a := by
  rw [Field.div_eq_mul_inv]
  have inv := Field.mul_inv_cancel nz
  grind

/-- One triangular permutation of the three independent masks matches the full
public simulator to the source for every deterministic disclosure of the FRI vector. -/
theorem simulateCoupling [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (a : Source B K) (air : Air K) (rel : Relation K) :
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    a.Honest m nodes rot z air rel →
    ∃ s : Translation B K, ∀ c : Coins B K, ∀ {V : Type} (fri : CompositionPad K → V),
      simulateOpenings m rot z air rel nodes fri (s.forward c) =
        a.answers m c nodes z (rot*z) fri := by
  classical
  intro nodes rot honest
  let ω : B := (Geometry.initialRoot : B)^128
  let b := simulatedSource m rot air
  obtain ⟨tr, paired⟩ := jointOpeningCoupling m σ frobenius fixed period decoded z ood
    a.witness b.witness air
  let shift := fun (r : Pads B) j i => r j i + tr j i
  have exactAt (r : Pads B) (x : K) (hx : x ∈ z :: nodes) :
      (x^65536-1)*((b.quotient r x).1 + x^65536*(b.quotient r x).2) =
        air x (row m b.witness r x) (row m b.witness r (rot*x)) := by
    have nz := offTraceOnCoset m σ frobenius fixed indices z ood x
      (currentAndNext m σ indices ω z x hx).1
    simp only [b, simulatedSource]
    simpa only [Semiring.mul_zero] using undoDivision
      (air x (row m b.witness r x) (row m b.witness r (rot*x))) _ nz
  have pair (r : Pads B) := (paired r).2 (a.quotient r) (b.quotient (shift r))
    (honest.quotient r) (exactAt (shift r))
  let s : Translation B K := ⟨tr, fun r => Classical.choose (pair r), a.deep⟩
  refine ⟨s, ?_⟩
  intro c V fri
  have rows (x : K) (hx : x ∈ z :: nodes) :
      row m b.witness (s.forward c).trace x = row m a.witness c.trace x ∧
      row m b.witness (s.forward c).trace (rot*x) = row m a.witness c.trace (rot*x) := by
    obtain ⟨curr, next⟩ := currentAndNext m σ indices ω z x hx
    exact ⟨(paired c.trace).1 _ curr, (paired c.trace).1 _ next⟩
  have qs (x : K) (hx : x ∈ z :: nodes) :
      chunks (b.quotient (s.forward c).trace) (s.forward c).quotient x =
        chunks (a.quotient c.trace) c.quotient x :=
    Classical.choose_spec (pair c.trace) c.quotient x hx
  have oo : b.ood m (s.forward c).trace (s.forward c).quotient z (rot*z) =
      a.ood m c.trace c.quotient z (rot*z) := by
    rw [Source.ood, Source.ood, (rows z (.head _)).1, (rows z (.head _)).2, qs z (.head _)]
  unfold simulateOpenings Source.answers
  dsimp only
  rw [oo]
  congr 1
  apply List.map_congr_left
  intro x hx
  have mem : x ∈ z :: nodes := .tail _ hx
  dsimp only [Source.query]
  rw [(rows x mem).1, qs x mem]
  have eval : padEval identityMap (s.forward c).composition x =
      padEval identityMap c.composition x + padEval identityMap (a.deep c.trace c.quotient) x :=
    evalPadAdd _ _ _ _
  rw [eval, honest.deep _ _ x hx, show ∀ u v : K, u + v - v = u from by intros; grind]

/-- Appendix C.4, Lemma 3, as equality of event counts for the compiled AIR.
The checked witness produces its quotient and DEEP terms by the existing coefficient
construction. The independent simulator on the right has only public inputs. -/
theorem compiledSimulation [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B]
    [DecidableEq K] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z lambda : K) (ood : ¬ ∃ b, m.apply b = z)
    (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (coins : List (Coins B K)) (unique : coins.Nodup) (all : ∀ c, c ∈ coins)
    {V : Type} (fri : CompositionPad K → V) (event : Answers K V → Bool) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let src := MaskedCoefficients.source m w.divided.masked z (rot*z) lambda
      (CompositionView.nonsingular m z ood).1
    coins.countP (fun c => event (src.answers m c nodes z (rot*z) fri)) =
      coins.countP (fun c => event (simulateOpenings m rot z (d.air m)
        (CompositionView.batched z (rot*z) lambda) nodes fri c)) := by
  intro rot nodes src
  obtain ⟨prep⟩ := MaskedCoefficients.prepared m w.divided.masked rot z lambda
    (CompositionView.nonsingular m z ood).1
  have honest := CompositionView.honestOfPrepared m src indices z lambda ood (d.air m) prep
    (fun r x _ => (AirQuotientView.split_identity w.divided r x).trans (w.opens r x))
  obtain ⟨s, paired⟩ := simulateCoupling m σ frobenius fixed period decoded z ood src _ _ honest
  exact s.uniform_counts _ _ (fun c => paired c fri) coins unique all event

end Fastpq.Security
