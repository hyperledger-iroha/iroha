import Fastpq.AirQuotientView
import Fastpq.NumeratorDomain

/-! The 4N inverse-transform output is stored by increasing degree. The division
reads N residue chains. Coefficients above the exclusive degree bound have passed
the producer's zero check and can be omitted from those chains. -/

-- Rust: crates/fastpq_prover/src/backend/polynomial_transform.rs::fn validate_coefficients(
-- Rust: crates/fastpq_prover/src/backend/polynomial_division.rs::fn divide(self, numerator:

namespace Fastpq.NumeratorResidues
open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate)
variable {F : Type u} [Field F]

/-- The retained coefficients at degrees j, j+N, j+2N, and, for the
first 195 residues, j+3N. -/
def chain (v : Nat → F) (j : Fin 65536) : List F :=
  [v j.val, v (65536+j.val), v (131072+j.val)] ++
    (if j.val < 195 then [v (196608+j.val)] else [])

omit [Field F] in
theorem degree (v : Nat → F) (j : Fin 65536) (i : Nat) (h : i < (chain v j).length) :
    j.val + 65536*i < 196803 := by
  unfold chain at h
  split at h <;> simp only [List.length_append, List.length_cons, List.length_nil] at h <;> omega

private theorem linear (n : Nat) (u v : Fin n → F) (x t : F) :
    evaluate (List.ofFn fun j => u j + t * v j) x =
      evaluate (List.ofFn u) x + t * evaluate (List.ofFn v) x := by
  induction n with
  | zero => simp only [List.ofFn_zero, evaluate]; grind
  | succ n ih =>
    simp only [List.ofFn_succ, evaluate]
    rw [ih (fun j => u j.succ) (fun j => v j.succ)]
    grind

private def block (v : Nat → F) (start : Nat) := List.ofFn (fun i : Fin 65536 => v (start+i.val))

omit [Field F] in
private theorem rangeBlock (v : Nat → F) (start : Nat) :
    (List.range 65536).map (fun i => v (start+i)) = block v start := by
  apply List.ext_getElem
  · simp only [block, List.length_map, List.length_range, List.length_ofFn]
  · intro i hi hj
    simp only [block, List.getElem_ofFn, List.getElem_map, List.getElem_range]

omit [Field F] in
private theorem fourBlocks (v : Nat → F) :
    (List.range 262144).map v =
      ((block v 0 ++ block v 65536) ++ block v 131072) ++ block v 196608 := by
  have appendBlock (start : Nat) : (List.range (start+65536)).map v =
      (List.range start).map v ++ block v start := by
    simp only [List.range_add, List.map_append, List.map_map, Function.comp_def, rangeBlock]
  have first : (List.range 65536).map v = block v 0 := by
    simpa only [Nat.zero_add] using rangeBlock v 0
  rw [show 262144 = 196608+65536 by decide, appendBlock,
    show 196608 = 131072+65536 by decide, appendBlock,
    show 131072 = 65536+65536 by decide, appendBlock, first]

private theorem evalChain (v : Nat → F) (tailZero : ∀ k, 196803 ≤ k → k < 262144 → v k = 0)
    (j : Fin 65536) (t : F) :
    evaluate (chain v j) t =
      v j.val + t * (v (65536+j.val) + t * (v (131072+j.val) + t * v (196608+j.val))) := by
  by_cases h : j.val < 195
  · simp only [chain, if_pos h, List.cons_append, List.nil_append, evaluate, Semiring.mul_zero,
      Semiring.add_zero]
  · rw [tailZero (196608+j.val) (by omega) (by omega)]
    simp only [chain, if_neg h, List.append_nil, evaluate, Semiring.mul_zero, Semiring.add_zero]

/-- The exact coefficient accesses of all accepted residue chains evaluate to the
entire natural-order coefficient array, also at points outside the numerator coset. -/
theorem reconstruct (v : Nat → F) (tailZero : ∀ k, 196803 ≤ k → k < 262144 → v k = 0) (x : F) :
    Quotient.fromResidues (List.ofFn (chain v)) 65536 x = evaluate ((List.range 262144).map v) x := by
  let t := x^65536
  have chainEval (j : Fin 65536) := evalChain v tailZero j t
  rw [Quotient.fromResidues, List.map_ofFn]
  change evaluate (List.ofFn (fun j => evaluate (chain v j) t)) x = _
  simp only [chainEval, linear, fourBlocks, Algebra.evalAppend, List.length_append,
    block, List.length_ofFn, Nat.zero_add]
  have t₂ : x^131072 = t*t := Semiring.pow_add x 65536 65536
  have t₃ : x^196608 = (t*t)*t := (Semiring.pow_add x 131072 65536).trans (congrArg (· * t) t₂)
  change _ = ((_ + t * _) + x^131072 * _) + x^196608 * _
  rw [t₂, t₃]
  grind only

attribute [local instance] Semiring.natCast

/-- All trace-subgroup points belong to the vanishing set of Xᴺ−1. -/
theorem tracePointOrder [IsCharP F QuerySampler.modulus] (i : Nat) :
    (((Geometry.initialRoot : F)^128)^i)^65536 = 1 := by
  let rot := (Geometry.initialRoot : F)^128
  have period : rot^65536 = 1 := by
    change ((Geometry.initialRoot : F)^128)^65536 = 1
    rw [NumeratorDomain.powPow]; exact Geometry.initial_domain.1
  change (rot^i)^65536 = 1
  rw [NumeratorDomain.powPow, Nat.mul_comm, ← NumeratorDomain.powPow, period, Semiring.one_pow]

private theorem allZero {n : Nat} (f : Fin n → F) (eq : List.ofFn f = List.replicate n 0)
    (j : Fin n) : f j = 0 := by
  have h := congrArg (fun l : List F => l[j.val]?) eq
  simpa only [List.getElem?_ofFn, j.isLt, dif_pos, List.getElem?_replicate,
    if_pos, Option.some.injEq] using h

/-- A numerator that vanishes on the complete execution subgroup passes *every*
per-residue remainder check of the descending division. -/
theorem vanishing_implies_zero_remainders [IsCharP F QuerySampler.modulus] (p : Fin 65536 → List F)
    (vanishes : ∀ i < 65536, Quotient.fromResidues (List.ofFn p) 65536
      (((Geometry.initialRoot : F)^128)^i) = 0) (j : Fin 65536) : (Quotient.divide (p j)).1 = 0 := by
  let rot := (Geometry.initialRoot : F)^128
  let nodes := (List.range 65536).map (fun i => rot^i)
  have distinct : nodes.Nodup := by
    apply List.pairwise_iff_getElem.mpr
    intro a b ha hb lt eq
    simp only [nodes, List.length_map, List.length_range] at ha hb
    simp only [nodes, List.getElem_map, List.getElem_range, rot, NumeratorDomain.powPow] at eq
    have same := NumeratorDomain.initialRootDistinct (128*a) (128*b) (by omega) (by omega) eq
    omega
  let remainder := (List.ofFn p).map (fun segment => (Quotient.divide segment).1)
  have eq : remainder = List.replicate 65536 0 := by
    apply OpeningPrivacy.sameCoefficients _ _ nodes distinct
    · simp only [remainder, List.length_map, List.length_ofFn, List.length_replicate]
    · simp only [remainder, List.length_map, List.length_ofFn, nodes, List.length_range, Nat.le_refl]
    · intro x hx
      obtain ⟨i, hi, rfl⟩ := List.mem_map.mp hx
      have h := Quotient.reconstruct (List.ofFn p) 65536 (rot^i)
      rw [vanishes i (List.mem_range.mp hi), tracePointOrder i] at h
      have zeros (n : Nat) : evaluate (List.replicate n (0:F)) (rot^i) = 0 := by
        induction n with
        | zero => rfl
        | succ n ih => simp only [List.replicate_succ, evaluate, ih, Semiring.mul_zero, Semiring.add_zero]
      change evaluate remainder (rot^i) = _
      rw [zeros]
      change 0 = evaluate remainder (rot^i) + (1 - 1 : F)*_ at h
      grind only
  apply allZero (fun k : Fin 65536 => (Quotient.divide (p k)).1) _ j
  simpa only [remainder, List.map_ofFn, Function.comp_def] using eq

end Fastpq.NumeratorResidues
