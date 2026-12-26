import Fastpq.Security.DeepReader
import Fastpq.Security.DeepReceipt

/-! Recover the five q77 frames from authenticated leaf payloads.
The receipt fixes each root and folding scalar. For each group the
decoded payload must agree with the entire reconstructed leaf, including
the coordinate omitted from the wire. Only the on-plan groups need an
opening. No equality of the unqueried codeword entries is assumed. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(

namespace Fastpq.Security.DeepOpened
open Lean.Grind QueryPaths QueryPathsAlgebra DeepGeometry
open DeepFrames (Backed nextBatch opening)
open DeepReader (Keys Decoders Opened reader)
open OracleStep (Link)
open QuerySampler (modulus)
noncomputable section
variable {B K : Type} [Field K]
  {g : K} {ctx : Nat} {ls : List Link} {rs : List VerifierSchedule.Vector}

variable (keys : Keys) (dec : Decoders B K)

/-- The commitment at this stage authenticates a vector of precisely
the stage arity at each supplied index. Its leaf ordering is the one
checked by the concrete butterfly. -/
structure Layer (d : Oracle.Table) (ctx : Nat) (link : Link) (stage : Stage) (β : K)
    (r : Frame K) (known : Samples K) : Prop where
  width : r.width = stage.width
  arity : r.arity = stage.arity
  fold : r.fold = (oracle stage [] β (fun _ => true)).fold
  opened : ∀ j ∈ r.indices, ∃ hj : j < stage.width, ∃ v : Fin stage.arity → K,
    Opened ctx d link (keys.group stage ⟨j,hj⟩) (dec.group stage) v ∧
      expand r known j = List.ofFn v

/-- The commitments occur after the row, quotient and OOD messages.
The next layer consumes the actual folded samples of its predecessor. -/
inductive Groups (d : Oracle.Table) (a : DeepDraws.Decoded g ctx ls rs) :
    List (Frame K) → Samples K → Prop where
  | five {r₀ r₁ r₂ r₃ r₄ : Frame K} {known : Samples K}
      (first : Layer keys dec d ctx a.l4 s₀ a.β0 r₀ known)
      (second : Layer keys dec d ctx a.l5 s₁ a.β1 r₁ (nextBatch known r₀))
      (third : Layer keys dec d ctx a.l6 s₂ a.β2 r₂ (nextBatch (nextBatch known r₀) r₁))
      (fourth : Layer keys dec d ctx a.l7 s₃ a.β3 r₃
        (nextBatch (nextBatch (nextBatch known r₀) r₁) r₂))
      (fifth : Layer keys dec d ctx a.l8 s₄ a.β4 r₄
        (nextBatch (nextBatch (nextBatch (nextBatch known r₀) r₁) r₂) r₃)) :
      Groups d a [r₀,r₁,r₂,r₃,r₄] known

variable [Field B] [IsCharP K modulus] {d : Oracle.Table} {known : Samples K}
  {a : DeepDraws.Decoded g ctx ls rs}

/-- Recover this layer from the typed leaf decoders. Uniqueness of
tagged outputs is used by the authenticated traversal of the table. -/
theorem step {link : Link} {stage : Stage} {β : K} {r : Frame K}
    {tail parsed : List (Frame K)} (unique : (d.map Oracle.output).Nodup)
    (layer : Layer keys dec d ctx link stage β r known)
    (rest : Backed (nextBatch known r) tail parsed) :
    Backed known (r :: tail)
      (DeepPaths.frame stage ((reader keys dec).word stage (LeafReader.fixed ctx d link))
        β (opening r) :: parsed) := by
  refine DeepFrames.pinned stage _ β layer.width layer.arity layer.fold ?_ rest
  intro _ j hj
  obtain ⟨bound,v,auth,eq⟩ := layer.opened j hj
  exact eq.trans (DeepReader.group unique keys dec stage ⟨j,bound⟩ auth).symm

/-- Choose the opening by its exact position in the five-frame plan.
The script never reads any higher index. -/
def openings (r₀ r₁ r₂ r₃ r₄ : Frame K) : Nat → DeepPaths.Opening K
  | 0 => opening r₀
  | 1 => opening r₁
  | 2 => opening r₂
  | 3 => opening r₃
  | 4 => opening r₄
  | _ => ⟨[],fun _ => [],fun _ => false⟩

/-- This is the opened-frames field of DeepReceipt.Bound for the typed
reader, specialized to the known samples of the receipt. -/
theorem backed {frames : List (Frame K)} (unique : (d.map Oracle.output).Nodup)
    (groups : Groups keys dec d a frames known) :
    ∃ op, Backed known frames (DeepReceipt.frames (reader keys dec) d a op) := by
  cases groups with
  | @five r₀ r₁ r₂ r₃ r₄ _ h₀ h₁ h₂ h₃ h₄ =>
    refine ⟨openings r₀ r₁ r₂ r₃ r₄,?_⟩
    exact step keys dec unique h₀ (step keys dec unique h₁ (step keys dec unique h₂
      (step keys dec unique h₃ (step keys dec unique h₄ .nil))))

end
end Fastpq.Security.DeepOpened
