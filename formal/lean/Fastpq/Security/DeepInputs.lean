import Fastpq.Security.DeepReader
import Fastpq.Security.DeepReceipt

/-! The OOD answer is a direct commitment at position 5. Recover its
payload from the verifier log itself. At the first evaluation point of
each sampled path, read both Merkle trees and evaluate the concrete
masked linear combination. No value at an unsampled point is needed. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(

namespace Fastpq.Security.DeepInputs
open Lean.Grind OpeningPrivacy FixedView FixedAirInputs FixedColumnGeometry
open Oracle OracleStep DeepReader VerifierSchedule
open LeafReader (fixed)
open QuerySampler (modulus)
noncomputable section
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] {ctx : Nat} {g : K} {log d : Table} {p : Proof}
  {q : Receipt} {base : Owners} {chain : WalkRefinement.Chain K}
  (keys : Keys) (dec : Decoders B K) (m : Map B K) (pub : Nat → PublicData K)

private theorem lookup_mem {c : Address} {y : Nat} (ok : lookup log c = some y) :
    (c,y) ∈ log := by
  obtain ⟨⟨a,z⟩,found,rfl⟩ := Option.map_eq_some_iff.mp ok
  obtain rfl : a = c := by simpa using List.find?_some found
  exact List.mem_of_find?_eq_some found

omit [Field B] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq K] in
theorem committed (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (hist : Prefix ctx log p program q.prior) (sub : log ⊆ d)
    (position : keys.ood.pos = 5) (leaf : keys.ood.path = [])
    {o : OodAnswers K} (read : dec.ood p.oodPayload = some o) :
    Opened ctx d a.l3 keys.ood dec.ood o := by
  refine ⟨p.oodPayload,?_,read⟩
  rw [position,leaf]
  exact .leaf (sub (lookup_mem (DeepDraws.roots hist a).2.2.1))

omit [IsCharP K modulus] in
theorem checked (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (ok : gate (WalkRefinement.owners base chain) q.prior.responses q.queries = true) :
    ∃ (alpha : VerifierSchedule.Vector) (z : Fp4),
      alpha.map (Tapes.fp4 g) = List.ofFn a.alpha ∧ Tapes.fp4 g z = a.z ∧
        base.ood alpha z = true := by
  have matchDraws := a.responses
  unfold gate at ok
  split at ok
  · next alpha z lam b0 b1 b2 b3 b4 shape =>
      rw [shape] at matchDraws
      simp only [List.map_cons,List.map_nil,List.cons.injEq,true_and,and_true] at matchDraws
      simp only [WalkRefinement.owners,Bool.and_eq_true] at ok
      exact ⟨alpha,z,matchDraws.1,matchDraws.2.1,ok.1.1.2⟩
  · contradiction

/-- The two decoded columns share the index i. The caller supplies the
computed scalar from the host and the leaf values read on its two paths. -/
def Starts (d : Table) (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (chain : WalkRefinement.Chain K) (o : OodAnswers K) :=
  ∀ i ∈ q.queries, ∃ (hi : i < 8388608) (v : Fin 301 → B) (r : DeepTables.Pair K),
    Opened ctx d a.l1 (keys.row ⟨i,hi⟩) dec.row v ∧
    Opened ctx d a.l2 (keys.pair ⟨i,hi⟩) dec.pair r ∧
    chain.valueAt i = r.mask + CompositionView.batched a.z (m.apply (rotation : B)*a.z)
      a.lam ((DeepVerifier.start m).position i) (fun j => m.apply (v j)) (r.low,r.high) o

/-- Only the OOD callback actually invoked by the schedule must agree
with the compiled AIR. Both arguments are read from the recorded tapes. -/
def Callback (base : Owners) (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (o : OodAnswers K) :=
  ∀ (alpha : VerifierSchedule.Vector) (z : Fp4),
    alpha.map (Tapes.fp4 g) = List.ofFn a.alpha → Tapes.fp4 g z = a.z →
    base.ood alpha z = HonestVerifier.oodAccepts
      (AirNumerator.compiledAir (pub ctx).ledger (pub ctx).statement a.alpha ((pub ctx).checker m))
      a.z o

theorem inputs (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses)
    (unique : (d.map output).Nodup)
    (ok : gate (WalkRefinement.owners base chain) q.prior.responses q.queries = true)
    {o : OodAnswers K} (opened : Opened ctx d a.l3 keys.ood dec.ood o)
    (callback : Callback m pub (q := q) base a o)
    (starts : Starts keys dec m (q := q) d a chain o) :
    HonestVerifier.oodAccepts
      (AirNumerator.compiledAir (pub ctx).ledger (pub ctx).statement a.alpha ((pub ctx).checker m))
      a.z ((reader keys dec).opened (fixed ctx d a.l3)) = true ∧
    ∀ i ∈ q.queries, chain.valueAt i = DeepReceipt.source m (reader keys dec) d a i := by
  obtain ⟨alpha,z,ha,hz,hit⟩ := checked (q := q) a ok
  constructor
  · rw [DeepReader.ood unique keys dec opened,← callback alpha z ha hz,hit]
  · intro i hi
    obtain ⟨lt,v,r,row,pair,eq⟩ := starts i hi
    exact eq.trans (DeepReader.initial_value unique keys dec m ⟨i,lt⟩ row pair opened
      a.z (m.apply (rotation : B)*a.z) a.lam).symm

end
end Fastpq.Security.DeepInputs
