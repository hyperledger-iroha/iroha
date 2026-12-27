import Fastpq.Security.DeepLog
import Fastpq.Security.DeepGroupLog
import Fastpq.Security.DeepClassical

/-! Appendix C.3. Compose the verifier schedule, parallel authentication
and the actual five-frame walk with replay. The two games use the same
typed payload correspondence. Neither takes successful reconstruction,
the verifier work bound, or an abstract legality property as an input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepEndToEnd
open Std Lean.Grind FixedAirInputs Oracle OracleStep DeepReader VerifierSchedule
open QuerySampler (modulus)
open VerifierLog (Attempt candidates)
noncomputable section
variable {B K R : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] (v : Verifier.Profile B K) (keys : Keys) (dec : Decoders B K)
  (pub : Nat → PublicData K) {s : Attempt K} {q : Receipt} {log d : Table}

def verifyAttempt (s : Attempt K) (log : Table) :=
  verify s.context log s.proof (WalkRefinement.owners s.base s.chain)

/-- Local Rust-to-model equations for an accepted receipt. The schedule
itself supplies a decoding, even when the field tapes have rejections. -/
structure Logged (s : Attempt K) (q : Receipt) (log : Table) : Prop where
  computation : MerkleExecution.Execution s q log
  payloads : ∀ a : DeepDraws.Decoded v.g s.context q.prior.links q.prior.responses,
    DeepLog.Inputs keys dec v.m pub s q a ∧
    DeepGroupLog.Decoded keys dec s.trees.fri s.proof a s.chain.frames
      (q.queries.map fun i => (i,s.chain.valueAt i))

theorem replay (typed : Typed log) (ok : verifyAttempt s log = some q)
    (run : Logged v keys dec pub s q log) (sub : log ⊆ d)
    (unique : (d.map output).Nodup) :
    DeepReplay.Accepts (fun ctx => DeepScript.protocol v.m v.g (reader keys dec) (pub ctx))
      s.context d q.prior.links q.final := by
  have path := VerifierSchedule.accepted typed ok
  obtain ⟨a⟩ := DeepDraws.of_accepted v.g path
  obtain ⟨inputs,groups⟩ := run.payloads a
  have seen := DeepLog.seen run.computation sub
  obtain ⟨ood,initial,terminal,degree⟩ :=
    DeepLog.recover keys dec v.m pub a path sub unique seen inputs
  have opened := DeepGroupLog.groups keys dec path.history a groups seen.fri
  exact DeepReceipt.replay v.m (reader keys dec) d pub typed ok a
    ⟨ood,degree,terminal,initial,DeepOpened.backed keys dec unique opened⟩

/-- A log can contain repeated cells, or rearrange the verifier's calls
relative to the order in which the player learned their answers. -/
theorem trace (typed : Typed d) (sub : log ⊆ d)
    (bad : ¬ Compiled.Satisfiable v.m (pub s.context)) (ok : verifyAttempt s log = some q)
    (run : Logged v keys dec pub s q log) :
    Nonempty (Verifier.Trace v
      (interpret (DeepReplay.policy (DeepClassical.scripts v (reader keys dec) pub))) d) := by
  have typedLog : Typed log := fun z hz => typed z (sub hz)
  have path := VerifierSchedule.accepted typedLog ok
  have recorded := List.Subset.trans path.recorded sub
  refine ⟨⟨s.context,pub s.context,bad,q.prior.links,path.nine,q.final,recorded,
    fun z hz => typed z (recorded hz),?_⟩⟩
  intro unique
  exact DeepReplay.semantic path.nine (replay v keys dec pub typedLog ok run sub unique)
    (fun _ h => DeepScript.continuation v.m v.g (reader keys dec) (pub s.context)
      v.sizes v.root h)

open Purified
variable [CommRing R] (attempts : Nat → Attempt K) {logs : Nat → Log alphabet}

/-- Only the verified log is constrained. In particular no correspondence
hypothesis refers to the rest of the projected quantum database. -/
def BoundLog (w : Nat) (log : Table) :=
  ∀ q, verifyAttempt (attempts w) log = some q → Logged v keys dec pub (attempts w) q log

omit [CommRing R] in
theorem observed {b : Outcome R logs}
    (run : BoundLog v keys dec pub attempts b.work (logs b.work).calls) :
    MerkleExecution.Observed v (reader keys dec) pub attempts b := by
  constructor
  intro q s log ok
  have info := run q ok
  refine ⟨info.computation,?_⟩
  intro unique
  exact replay v keys dec pub (logs b.work).possible ok info
    (fun _ h => List.mem_append_left _ (List.mem_eraseDups.mpr h)) unique

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem quantum (e : HybridExample.Embedding R) (h : R) (root : 2*h^2 = 1)
    {bs : List (Outcome R logs)}
    (run : Circuit (q77 h root) (2^40) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))))
    (ok : ∀ b ∈ bs, BoundLog v keys dec pub attempts b.work (logs b.work).calls) :
    readWork (event v (candidates pub attempts) logs)
      (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))) ≤ e.f (1/2^114) :=
  MerkleExecution.quantum_example v (reader keys dec) pub attempts e h root run
    (fun b hb => observed v keys dec pub attempts (ok b hb))

end
end Fastpq.Security.DeepEndToEnd
