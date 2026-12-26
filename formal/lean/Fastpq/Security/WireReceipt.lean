import Fastpq.Security.DeepWire

/-! One decoding suffices. The log fixes every challenge and every
commitment, so a typed host checks only its actual payloads. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(

namespace Fastpq.Security.DeepWire
open Lean.Grind FieldRealization DeepPayload DeepGeometry QueryPaths QueryPathsAlgebra
open FixedAirInputs
open VerifierLog (Attempt)
open VerifierSchedule (Receipt)
open DeepFrames (nextBatch)
noncomputable section

private theorem vector_eq {K : Type} {n : Nat} {f g : Fin n → K}
    (h : List.ofFn f = List.ofFn g) : f = g := by
  funext i
  have eq := congrArg (fun xs : List K => xs[i.val]?) h
  simpa using eq

/-- The typed reading is unique even if many raw encodings could have
produced the same decoded response. Here both raw links and responses
are fixed by a receipt. -/
theorem unique {K : Type} [Field K] {g : K} {ctx ls rs}
    (a b : DeepDraws.Decoded g ctx ls rs) : a = b := by
  have links := a.linkEq.symm.trans b.linkEq
  have values := a.responses.symm.trans b.responses
  simp only [List.cons.injEq,and_true] at links
  -- Keep the 923-entry vector opaque when separating the scalar responses.
  have split := List.cons.inj (List.cons.inj values).2
  have alpha : a.alpha = b.alpha := vector_eq split.1
  have scalars := split.2
  simp only [List.cons.injEq,and_true] at scalars
  cases a
  cases b
  dsimp only at links alpha scalars
  rcases links with ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  rcases scalars with ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  cases alpha
  rfl

variable (v : Verifier.Profile Base Extension) (p : Labels) (pub : Nat → PublicData Extension)
  {s : Attempt Extension} {q : Receipt} {log : Oracle.Table}

/-- The actual multiproof scan, byte encodings and arithmetic suffice
for both oracle models. Known samples are propagated using the preceding
frame and do not have to be supplied by the host a second time. -/
theorem logged (a : DeepDraws.Decoded v.g s.context q.prior.links q.prior.responses)
    (exec : MerkleExecution.Execution s q log)
    (raw : Initial v pub s q a p)
    {r₀ r₁ r₂ r₃ r₄ : Frame Extension}
    (order : s.chain.frames = [r₀,r₁,r₂,r₃,r₄])
    (data : let x := q.queries.map (fun i => (i,s.chain.valueAt i))
            let y := nextBatch x r₀
            let z := nextBatch y r₁
            let w := nextBatch z r₂
            Layer p (s.trees.fri 0) (s.proof.fri 0) s₀ a.β0 r₀ x ∧
            Layer p (s.trees.fri 1) (s.proof.fri 1) s₁ a.β1 r₁ y ∧
            Layer p (s.trees.fri 2) (s.proof.fri 2) s₂ a.β2 r₂ z ∧
            Layer p (s.trees.fri 3) (s.proof.fri 3) s₃ a.β3 r₃ w ∧
            Layer p (s.trees.fri 4) (s.proof.fri 4) s₄ a.β4 r₄ (nextBatch w r₃)) :
    DeepEndToEnd.Logged v (keys p) decoders pub s q log := by
  refine ⟨exec,?_⟩
  intro b
  rw [unique b a]
  refine ⟨inputs v pub s q a raw,?_⟩
  rw [order]
  obtain ⟨h₀,h₁,h₂,h₃,h₄⟩ := data
  exact .five (layer (by decide) h₀) (layer (by decide) h₁) (layer (by decide) h₂)
    (layer (by decide) h₃) (layer (by decide) h₄)

end
end Fastpq.Security.DeepWire
