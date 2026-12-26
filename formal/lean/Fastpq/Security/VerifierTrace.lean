import Fastpq.Security.TraceData
import Fastpq.Security.ReceiptGame

/-! The verifier's transcript pass fixes the five fold challenges and the
initial indices before any openings are read. The second pass runs the
concrete owners on that same transcript. A classical submission selects
its trace from the player's table. A copied quantum log is matched against
the generated trace including repeated reads and the worker order. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(

namespace Fastpq.Security.VerifierTrace
open FieldRealization DeepWire FixedAirInputs VerifierSchedule
open Oracle (Table)
open VerifierLog (Attempt)
noncomputable section

/-- Project the same transcript up to the final query message. -/
def transcript (x : Input) (d : Table) : Option Receipt := do
  let s ← program.foldlM (advance x.ctx d x.proof) (Cursor.mk [] [])
  let y ← lookup d (OracleStep.draw x.ctx s.links)
  match DecoderRefinement.run 10 (materialize 10 y) with
  | .queries qs => return ⟨s,y,qs⟩
  | _ => none

set_option maxRecDepth 4096 in
theorem prefix_eq (x : Input) (d : Table) {o : Owners} {q : Receipt}
    (ok : verify x.ctx d x.proof o = some q) : transcript x d = some q := by
  unfold verify at ok
  obtain ⟨s,prior,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨y,ey,tail⟩ := Option.bind_eq_some_iff.mp rest
  unfold transcript
  rw [prior]
  simp only [bind,Option.bind_some,ey]
  unfold finish at tail
  split at tail
  · next qs eq =>
    rw [eq]
    split at tail
    · exact tail
    · contradiction
  · contradiction

/-- These values are inspected only on a successful transcript pass. -/
def receipt (x : Input) (d : Table) :=
  (transcript x d).getD ⟨⟨[],[]⟩,0,[]⟩

variable (v : Verifier.Profile Base Extension) (p : Labels) (pub : Nat → PublicData Extension)
  (x : Input)

def record (q : Receipt) : Table :=
  TraceCalls.record x.scheduler (build v p pub x (read v.g q) q.queries true) q

def attempt (log : Table) : Attempt Extension :=
  let q := receipt x log
  build v p pub x (read v.g q) q.queries (decide (log = record v p pub x q))

/-- The trace guard cannot discard a successful generated run, for
any worker schedule or number of shared Merkle parents. -/
theorem complete {log : Table} {q : Receipt} (eq : log = record v p pub x q)
    (ok : DeepEndToEnd.verifyAttempt (build v p pub x (read v.g q) q.queries true)
      log = some q) :
    DeepEndToEnd.verifyAttempt (attempt v p pub x log) log = some q := by
  have same : receipt x log = q := by
    rw [receipt,prefix_eq x log ok]
    rfl
  simpa only [attempt,same,decide_eq_true eq] using ok

/-- Checking the transcript, call arguments, roots and arithmetic implies
all of the equations used in the verifier reduction. -/
theorem logged {log : Table} (typed : Typed log) {q : Receipt}
    (ok : DeepEndToEnd.verifyAttempt (attempt v p pub x log) log = some q) :
    DeepEndToEnd.Logged v (keys p) DeepPayload.decoders pub (attempt v p pub x log) q log := by
  have same : receipt x log = q := by
    rw [receipt,prefix_eq x log ok]
    rfl
  simp only [attempt,same] at ok ⊢
  apply checked v p pub x typed ok
  intro h
  have eq := of_decide_eq_true h
  rw [h,eq]
  exact TraceCalls.execution x.scheduler _ q

/-- A submission can reuse any number of reads. Every callback must be
answered by a cell already in the table. -/
def calls (d : Table) : Table :=
  let out := record v p pub x (receipt x d)
  if out ⊆ d then out else []

theorem submitted (d : Table) : calls v p pub x d ⊆ d := by
  unfold calls
  dsimp only
  split
  · assumption
  · exact List.nil_subset _

def host (submit : Nat → Table → Input) :
    ReceiptGame.Host v (keys p) DeepPayload.decoders pub where
  attempt w d := attempt v p pub (submit w d) (calls v p pub (submit w d) d)
  calls w d := calls v p pub (submit w d) d
  submitted w d := submitted v p pub (submit w d) d
  typed w d hd _ h := logged v p pub (submit w d)
    (fun z hz => hd z (submitted v p pub (submit w d) d hz)) h

theorem classical (submit : Nat → Table → Input) (player : ReceiptGame.Player (2^40)) :
    Game.prob (ReceiptGame.run v (keys p) DeepPayload.decoders pub
      (host v p pub submit) player []) < 1/2^157 :=
  ReceiptGame.example_bound v (keys p) DeepPayload.decoders pub (host v p pub submit) player

end
end Fastpq.Security.VerifierTrace
