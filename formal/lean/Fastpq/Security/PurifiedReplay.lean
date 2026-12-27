import Fastpq.Security.PurifiedCopy
import Fastpq.Security.DeepReplay

/-! Specialization to the deep verifier's scripted execution. Each
public context selects a fixed statement. For a successful receipt it
suffices to check the replay on this particular sequence of recovered
roots and raw tapes. The policy and the quantified continuation condition
used by the oracle bound are then derived. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Purified
open Std Lean.Grind Oracle OracleStep VerifierSchedule FixedAirInputs QuerySampler
noncomputable section
variable {B K R : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] [CommRing R]
variable (v : Verifier.Profile B K) (read : DeepScript.Reader LeafReader.Message B K)
  (pub : Nat → PublicData K) (attempts : Nat → Candidate K)
  {logs : Nat → Log alphabet}

def scripts (ctx : Nat) : DeepReplay.Program := DeepScript.protocol v.m v.g read (pub ctx)

/-- The remaining evidence is local to one concrete receipt and its
actual table. In particular, it has no universally quantified oracle
continuation and no assertion about amplitudes. -/
structure Replay (b : Outcome R logs) : Prop where
  checked : ∀ a,
    verify (attempts b.work).ctx (logs b.work).calls (attempts b.work).proof
      (attempts b.work).owners = some a →
    let c := attempts b.work
    let d := (logs b.work).calls.eraseDups ++ b.other
    c.pub = pub c.ctx ∧
    QueryPaths.verifyQ77 (raw (draw c.ctx a.prior.links) a.final) c.valueAt
      c.frames c.terminal = true ∧
    (logs b.work).calls.length ≤ FrontierCount.work a.queries c.frames ∧
    ((d.map output).Nodup →
      DeepReplay.Accepts (scripts v read pub) c.ctx d a.prior.links a.final)

omit [CommRing R] in
theorem Replay.corresponds {b : Outcome R logs} (ok : Replay v read pub attempts b) :
    Corresponds v (DeepReplay.policy (scripts v read pub)) attempts b := by
  constructor
  intro a receipt
  obtain ⟨fixed,checked,fit,accepts⟩ := ok.checked a receipt
  refine ⟨checked,fit,?_⟩
  intro distinct
  have h := VerifierSchedule.accepted (logs b.work).possible receipt
  rw [fixed]
  exact DeepReplay.semantic h.nine (accepts distinct) (fun _ legal =>
    DeepScript.continuation v.m v.g read _ v.sizes v.root legal)

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- The complete numerical implication for circuits in the copied-log
representation. Successful work labels are chosen by the translated
verifier and falsity of their public statement. -/
theorem replay_example (e : HybridExample.Embedding R) (h : R) (root : 2*h^2 = 1)
    {bs : List (Outcome R logs)}
    (run : Circuit (q77 h root) (2^40) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))))
    (ok : ∀ z ∈ bs, Replay v read pub attempts z) :
    readWork (event v attempts logs) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))) ≤
      e.f (1/2^114) :=
  copied_example v (DeepReplay.policy (scripts v read pub)) attempts e h root run
    (fun z hz => (ok z hz).corresponds v read pub attempts)

end
end Fastpq.Security.Purified
