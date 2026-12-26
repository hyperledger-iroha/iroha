import Fastpq.Security.ByteVerifier

/-! The q77 process observer sees a completed-work report or a rejection.
It has no access to the result slot. The counters here count calls before
any repeated addresses are removed from the oracle table. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn notify_registered(

namespace Fastpq.Security.VerifierReport
open FieldRealization VerifierSchedule FixedAirInputs FrontierCount
open FrameBinding (labels)
open QueryPaths (Frame)
noncomputable section

structure Work where
  bytes : Nat
  evaluations : Nat
  leaves : Nat
  parents : Nat
  hashCalls : Nat
  messages : Nat
  tapeBytes : Nat
  folds : Nat
  terminal : Nat

def tally (n : Nat) : List (Frame Extension) → Nat × Nat × Nat
  | [] => (0,0,0)
  | r::rs =>
    let rest := tally r.indices.length rs
    (n + rest.1, r.indices.length + rest.2.1,
      hashes r.width.log2 r.indices + rest.2.2)

theorem tally_exact (n : Nat) (rs : List (Frame Extension)) :
    (tally n rs).2.1 + (tally n rs).2.2 = rounds rs := by
  induction rs generalizing n with
  | nil => rfl
  | cons r rs ih =>
    have same := ih r.indices.length
    simp only [tally,rounds,tree]
    omega

def report (bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) : Work :=
  let t := tally q.queries.length s.chain.frames
  let leaves := 2*q.queries.length + 1 + t.2.1
  let parents := 2*hashes 23 q.queries + 1 + t.2.2
  ⟨bytes,1,leaves,parents,leaves+parents+9+1,10,30920,t.1,s.chain.terminal.length⟩

theorem count (bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) :
    (report bytes s q).hashCalls + (report bytes s q).messages =
      work q.queries s.chain.frames := by
  have eq := tally_exact q.queries.length s.chain.frames
  simp only [report,work,tree]
  omega

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (r : ByteVerifier.Request) (log : Oracle.Table)

set_option maxRecDepth 4096 in
theorem measured (typed : Typed log) {root : Nat} {q : Receipt}
    (ok : ByteVerifier.decideFrame v pub r log = some (root,q)) :
    let w := report r.bytes.length (ByteVerifier.attempt v pub r log) q
    w.hashCalls + w.messages = log.length ∧ w.hashCalls ≤ 5983 ∧
      w.messages = 10 ∧ w.tapeBytes = 30920 ∧ w.terminal = 128 := by
  let a := ByteVerifier.attempt v pub r log
  have checked : DeepEndToEnd.verifyAttempt a log = some q := by
    rw [show a = _ from rfl,ByteVerifier.equivalent,ok]
    rfl
  have run := (ByteVerifier.logged v pub r log typed checked).computation
  have path := VerifierSchedule.accepted typed checked
  have len := (MerkleExecution.permutation run).length_eq.trans (VerifierLog.count a q path.nine)
  have cap := MerkleExecution.budget typed checked run
  have total := (count r.bytes.length a q).trans len.symm
  change (report _ a q).hashCalls + 10 = log.length at total
  refine ⟨total,?_,rfl,rfl,?_⟩
  · change (report r.bytes.length a q).hashCalls ≤ 5983
    omega
  · obtain ⟨d,h,_⟩ := ByteVerifier.accepted v pub r log typed ok
    simp only [report,ByteVerifier.attempt,h]
    exact List.length_ofFn (f := d.terminal)

inductive Event where
  | rejected
  | completed (result : Work)

/-- Normal return of the observer. Its actions can change any private state σ. -/
def notify {σ : Type} (callback : Event → σ) (result : Option (Nat × Receipt)) :
    Option (Nat × Receipt) × σ :=
  let event := match result with
    | none => Event.rejected
    | some (_,q) => Event.completed (report r.bytes.length (ByteVerifier.attempt v pub r log) q)
  (result,callback event)

theorem unchanged {σ : Type} (callback : Event → σ) (result : Option (Nat × Receipt)) :
    (notify v pub r log callback result).1 = result := rfl

end
end Fastpq.Security.VerifierReport
