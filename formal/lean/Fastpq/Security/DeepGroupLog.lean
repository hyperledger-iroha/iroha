import Fastpq.Security.DeepOpened

/-! Derive typed group openings from the five frontier logs. The data
correspondence uses the positions and decoded leaf vectors of the given
proof, independently of the oracle table. The transcript fixes the five
root labels. The logged leaf and shared parent calls then give a path to
each of those roots, including every queried sibling of a shared parent. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const GROUP_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(

namespace Fastpq.Security.DeepGroupLog
open Lean.Grind QueryPaths QueryPathsAlgebra DeepGeometry
open DeepFrames (nextBatch)
open DeepReader (Keys Decoders)
open OracleStep (Link)
open VerifierLog (Tree opening layers route)
open VerifierSchedule (Cursor Prefix Proof program)
noncomputable section
variable {B K : Type} [Field K] {g : K} {ctx : Nat} {ls : List Link}
  {rs : List VerifierSchedule.Vector} (keys : Keys) (dec : Decoders B K)

/-- Only wire associations occur here. Position labels and the sequence
of left/right turns must identify the exact logged leaf. Its payload must
decode to the full expanded group in the order used by the butterfly. -/
structure Layer (t : Tree) (root : Nat) (stage : Stage) (β : K)
    (r : Frame K) (known : Samples K) : Prop where
  width : r.width = stage.width
  arity : r.arity = stage.arity
  fold : r.fold = (oracle stage [] β (fun _ => true)).fold
  target : t.digest r.width.log2 0 = root
  data : ∀ j ∈ r.indices, ∃ hj : j < stage.width, ∃ v : Fin stage.arity → K,
    (keys.group stage ⟨j,hj⟩).pos = t.pos 0 j ∧
    (keys.group stage ⟨j,hj⟩).path = route t r.width.log2 0 j [] ∧
    dec.group stage (t.payload j) = some v ∧ expand r known j = List.ofFn v

/-- Ordered proof roots and decoded wire frames. Neither a partial
oracle table nor a verification outcome is an argument. -/
inductive Decoded (ts : Nat → Tree) (proof : Proof) (a : DeepDraws.Decoded g ctx ls rs) :
    List (Frame K) → Samples K → Prop where
  | five {r₀ r₁ r₂ r₃ r₄ : Frame K} {known : Samples K}
      (first : Layer keys dec (ts 0) (proof.fri 0) s₀ a.β0 r₀ known)
      (second : Layer keys dec (ts 1) (proof.fri 1) s₁ a.β1 r₁ (nextBatch known r₀))
      (third : Layer keys dec (ts 2) (proof.fri 2) s₂ a.β2 r₂ (nextBatch (nextBatch known r₀) r₁))
      (fourth : Layer keys dec (ts 3) (proof.fri 3) s₃ a.β3 r₃
        (nextBatch (nextBatch (nextBatch known r₀) r₁) r₂))
      (fifth : Layer keys dec (ts 4) (proof.fri 4) s₄ a.β4 r₄
        (nextBatch (nextBatch (nextBatch (nextBatch known r₀) r₁) r₂) r₃)) :
      Decoded ts proof a [r₀,r₁,r₂,r₃,r₄] known

variable {d : Oracle.Table} {ts : Nat → Tree} {known : Samples K}

/-- A complete binary layer has height log₂(width). All five profile
widths satisfy this equation, so there is no auxiliary index-size
assumption on the logged paths. -/
theorem step {t : Tree} {root : Nat} {stage : Stage} {β : K} {r : Frame K} {link : Link}
    (power : 2^stage.width.log2 = stage.width)
    (target : link.root = root) (decoded : Layer keys dec t root stage β r known)
    (seen : opening ctx t r.width.log2 r.indices ⊆ d) :
    DeepOpened.Layer keys dec d ctx link stage β r known := by
  refine ⟨decoded.width,decoded.arity,decoded.fold,?_⟩
  intro i hi
  obtain ⟨bound,v,pos,path,eq,values⟩ := decoded.data i hi
  refine ⟨bound,v,⟨t.payload i,?_,eq⟩,values⟩
  have fit : i < 2^r.width.log2 := by rw [decoded.width,power]; exact bound
  rw [pos,path,target,← decoded.target]
  exact VerifierLog.authenticated ctx t hi fit seen

omit [Field K] in
private theorem split {i : Nat} {r : Frame K} {tail : List (Frame K)}
    (seen : layers ts ctx i (r::tail) ⊆ d) :
    opening ctx (ts i) r.width.log2 r.indices ⊆ d ∧ layers ts ctx (i+1) tail ⊆ d := by
  rw [layers] at seen
  exact ⟨List.Subset.trans (List.subset_append_left ..) seen,
    List.Subset.trans (List.subset_append_right ..) seen⟩

/-- A verified prefix fixes roots four through eight to the five FRI
commitments. The full oracle table need only contain the logged layers,
which may be reordered or shared with other calls. -/
theorem groups {log : Oracle.Table} {proof : Proof} {cur : Cursor} {frames : List (Frame K)}
    (history : Prefix ctx log proof program cur)
    (a : DeepDraws.Decoded g ctx cur.links cur.responses)
    (decoded : Decoded keys dec ts proof a frames known)
    (seen : layers ts ctx 0 frames ⊆ d) :
    DeepOpened.Groups keys dec d a frames known := by
  obtain ⟨_,_,_,e₀,e₁,e₂,e₃,e₄,_⟩ := DeepDraws.roots history a
  cases decoded with
  | five h₀ h₁ h₂ h₃ h₄ =>
    obtain ⟨m₀,rest⟩ := split seen
    obtain ⟨m₁,rest⟩ := split rest
    obtain ⟨m₂,rest⟩ := split rest
    obtain ⟨m₃,rest⟩ := split rest
    obtain ⟨m₄,_⟩ := split rest
    exact .five (step keys dec (by decide +kernel) e₀ h₀ m₀)
      (step keys dec (by decide +kernel) e₁ h₁ m₁)
      (step keys dec (by decide +kernel) e₂ h₂ m₂)
      (step keys dec (by decide +kernel) e₃ h₃ m₃)
      (step keys dec (by decide +kernel) e₄ h₄ m₄)

end
end Fastpq.Security.DeepGroupLog
