import Fastpq.Security.PrivacyCRT
import Fastpq.NumeratorDomain

/-! Appendix C.4. The 77 distinct base queries and the additional nonbase
point determine all 78 quotient-pad coefficients. Each conditional vector
of high-chunk answers has exactly one preimage for any fixed unmasked high
chunk, including when the nonbase point belongs to a quadratic subfield. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUOTIENT_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const COSET_OFFSET:
-- Rust: crates/fastpq_prover/src/backend/quotient_pair_masking.rs::fn apply(&self, quotient:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy
open Sumeragi.Availability.Interpolation (interpolatingPolynomial)
attribute [local instance] Semiring.natCast

variable {B K : Type} [Field B] [Field K] [IsCharP B QuerySampler.modulus]

/-- Decoding gives strictly increasing in-range indices. The actual LDE
root has full order, and the coset offset and field embedding are injective
on the corresponding powers. -/
theorem q77PadNodes (m : Map B K) {tape indices : List Nat}
    (decoded : QuerySampler.decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) :
    (z :: indices.map (fun i => m.apply (queryPoint i))).Nodup := by
  obtain ⟨_,sorted,bounded⟩ := QuerySampler.accepted_geometry decoded
  apply List.nodup_cons.mpr
  constructor
  · intro mem
    obtain ⟨i,_,hi⟩ := List.mem_map.mp mem
    exact ood ⟨_,hi⟩
  · rw [List.Nodup,List.pairwise_map]
    apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt eq
    have ne := Nat.ne_of_lt (List.pairwise_iff_getElem.mp sorted i j hi hj lt)
    have a := bounded _ (List.getElem_mem hi)
    have b := bounded _ (List.getElem_mem hj)
    have offset : (Geometry.initialOffset : B) ≠ 0 :=
      fun h => (by decide : Geometry.initialOffset ≠ 0)
        ((IsCharP.natCast_eq_zero_iff_of_lt QuerySampler.modulus (by decide)).mp h)
    have points := m.injective eq
    simp only [queryPoint] at points
    have roots := congrArg (fun u => (Geometry.initialOffset:B)⁻¹*u) points
    simp only [← Semiring.mul_assoc, Field.inv_mul_cancel offset, Semiring.one_mul] at roots
    exact ne (NumeratorDomain.initialRootDistinct _ _ a b roots)

/-- Evaluation of the actual q77 pad is a bijection onto assignments to
the queried nodes. Coefficients use the producer's increasing order. -/
theorem q77PadUnique (m : Map B K) {tape indices : List Nat}
    (decoded : QuerySampler.decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (target : K → K) :
    ∃ t : FixedView.QuotientPad K,
      (∀ x ∈ z :: indices.map (fun i => m.apply (queryPoint i)),
        padEval identityMap t x = target x) ∧
      ∀ s : FixedView.QuotientPad K,
        (∀ x ∈ z :: indices.map (fun i => m.apply (queryPoint i)),
          padEval identityMap s x = target x) → s = t := by
  classical
  let nodes := z :: indices.map (fun i => m.apply (queryPoint i))
  have count : nodes.length = 78 := by simp [nodes, (QuerySampler.accepted_geometry decoded).1]
  have unique := q77PadNodes m decoded z ood
  obtain ⟨p, bound, hit⟩ := interpolatingPolynomial nodes unique target
  obtain ⟨t, extendsEval⟩ := padExtend identityMap p 78 (count ▸ bound)
  have atTarget (x : K) (hx : x ∈ nodes) : padEval identityMap t x = target x := by
    rw [extendsEval,hit x hx]
    simp only [identityMap,List.map_id]
  refine ⟨t,atTarget,?_⟩
  intro s hs
  have polys : List.ofFn s = List.ofFn t := by
    apply sameCoefficients _ _ nodes unique (by simp) (by simp [count])
    intro x hx
    simpa only [padEval,identityMap,List.map_id] using (hs x hx).trans (atTarget x hx).symm
  funext i
  have coeff := congrArg (fun l => l[i.val]?) polys
  simpa only [List.getElem?_eq_getElem (by simp : i.val < (List.ofFn s).length),
    List.getElem?_eq_getElem (by simp : i.val < (List.ofFn t).length),
    List.getElem_ofFn, Option.some.injEq] using coeff

end Fastpq.Security
