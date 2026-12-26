import Fastpq.Security.TraceAcceptance

/-! The final transcript challenge, the post-challenge verifier calls and
the root returned to the caller. The option projection retains success
and every rejection, without distinguishing between error variants. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(

namespace Fastpq.Security.VerifierDecision
open FieldRealization FixedAirInputs VerifierSchedule VerifierTrace
open FrameBinding (labels)
open DeepEndToEnd (verifyAttempt)
noncomputable section

structure Checks where
  plans : Bool
  geometry : Bool
  ood : Bool
  authenticate : Bool
  chains : Bool

def Checks.pass (c : Checks) : Bool :=
  c.plans && c.geometry && c.ood && c.authenticate && c.chains

/-- A transcript with an incorrect scalar layout cannot reach the query checks. -/
def checks (o : Owners) (r : Receipt) : Option Checks :=
  match r.prior.responses.reverse with
  | [[],alpha,[z],[lam],[b0],[b1],[b2],[b3],[b4]] =>
    some ⟨o.plans r.queries,o.geometry,o.ood alpha z,o.authenticate,
      o.chains alpha z lam [b0,b1,b2,b3,b4] r.queries⟩
  | _ => none

def checked (o : Owners) (r : Receipt) : Option Receipt :=
  (checks o r).bind fun c => if c.pass then some r else none

theorem checked_eq (o : Owners) (r : Receipt) :
    checked o r = if gate o r.prior.responses r.queries then some r else none := by
  unfold checked checks gate
  split
  · next _ _ _ _ _ _ _ _ he => rw [he]; rfl
  · split <;> first | rfl | grind only

theorem transcript_eq (x : Input) (log : Oracle.Table) (o : Owners) :
    (transcript x log).bind (checked o) = verify x.ctx log x.proof o := by
  unfold transcript verify
  simp only [bind, Option.bind_assoc]
  apply congrArg (Option.bind _)
  funext s
  apply congrArg (Option.bind _)
  funext y
  cases DecoderRefinement.run 10 (materialize 10 y) <;> try rfl
  exact checked_eq o _

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (x : Input) (log : Oracle.Table)

/-- Every owner reads the decoded data and the challenges from this transcript. -/
def post (q : Receipt) : Option Checks :=
  let s := direct v pub x q
  let c := VerifierTrace.owners v pub x (decide (log = record v labels pub x q))
  checks (WalkRefinement.owners c s.chain) q

def run : Option Receipt := do
  let q ← transcript x log
  let c ← post v pub x log q
  if c.pass then some q else none

set_option maxRecDepth 4096 in
theorem exact_decision :
    run v pub x log = verifyAttempt (attempt v labels pub x log) log := by
  let s := attempt v labels pub x log
  change _ = verify x.ctx log x.proof (WalkRefinement.owners s.base s.chain)
  rw [← transcript_eq]
  unfold run
  cases h : transcript x log with
  | none => simp only [bind,Option.bind_none]
  | some r =>
    have eq : receipt x log = r := by rw [receipt,h]; rfl
    simp only [bind,Option.bind_some,s,attempt,eq]
    rfl

theorem evidence (typed : Typed log) {q : Receipt} (ok : run v pub x log = some q) :
    DeepEndToEnd.Logged v (DeepWire.keys labels) DeepPayload.decoders pub
      (attempt v labels pub x log) q log ∧ log.length ≤ 5993 := by
  rw [exact_decision] at ok
  have exec := logged v labels pub x typed ok
  exact ⟨exec,MerkleExecution.budget typed ok exec.computation⟩

end
end Fastpq.Security.VerifierDecision
