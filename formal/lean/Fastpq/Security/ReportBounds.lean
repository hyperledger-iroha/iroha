import Fastpq.Security.ReturnWidth
import Fastpq.Security.ReportExecution

/-! A successful walk alone bounds the work in the linked continuation.
Use the bytes actually consumed by round ten. Even if the oracle table
contains entries outside its sampling alphabet, an accepted frame has
77 queries, five rounds and room for every reporting addition. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(

namespace Fastpq.Security.ReportBounds
open FieldRealization FixedAirInputs VerifierSchedule VerifierReport
open ReportMachine ReportExecution
open StatementVerifier (pub)
open Implementation (request)
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

theorem decoded {bs : List UInt8} {qs : List Nat}
    (ok : DecoderRefinement.run 10 bs = .queries qs) :
    QuerySampler.decode (DecoderRefinement.words bs) = some qs := by
  rw [DecoderRefinement.correspondence] at ok
  split at ok
  · contradiction
  split at ok
  · contradiction
  change (QuerySampler.decode (DecoderRefinement.words bs)).elim
    DecoderRefinement.Result.exhausted DecoderRefinement.Result.queries = .queries qs at ok
  cases h : QuerySampler.decode (DecoderRefinement.words bs) <;> rw [h] at ok
  · contradiction
  · cases ok
    rfl

theorem path {s : VerifierLog.Attempt Extension} {q : Receipt} {log : Oracle.Table}
    (ok : DeepEndToEnd.verifyAttempt s log = some q) :
    ∃ tape, QuerySampler.decode tape = some q.queries ∧
      QueryPaths.verifyQ77 tape s.chain.valueAt s.chain.frames s.chain.terminal = true := by
  unfold DeepEndToEnd.verifyAttempt VerifierSchedule.verify at ok
  obtain ⟨c,_,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨y,_,tail⟩ := Option.bind_eq_some_iff.mp rest
  cases h : DecoderRefinement.run 10 (VerifierSchedule.materialize 10 y) with
  | queries qs =>
    rw [h] at tail
    simp only [VerifierSchedule.finish] at tail
    split at tail
    · next g =>
      cases tail
      have dec := decoded h
      have good : WalkRefinement.check s.chain qs = true := by
        unfold VerifierSchedule.gate at g
        split at g
        · simp only [WalkRefinement.owners,Bool.and_eq_true] at g
          exact g.2.2
        · contradiction
      rw [WalkRefinement.check_eq s.chain dec,Bool.and_eq_true] at good
      exact ⟨_,dec,good.2⟩
    · contradiction
  | _ => rw [h] at tail; contradiction

theorem work (bytes : Nat) {s : VerifierLog.Attempt Extension} {q : Receipt} {log : Oracle.Table}
    (ok : DeepEndToEnd.verifyAttempt s log = some q) :
    (report bytes s q).hashCalls ≤ 5983 ∧ (report bytes s q).folds ≤ 385 := by
  obtain ⟨_,query,walk⟩ := path ok
  have bound := FrontierCount.accepted query walk
  rw [← VerifierReport.count bytes s q] at bound
  have count := (QuerySampler.accepted_geometry query).1
  simp only [QueryPaths.verifyQ77,query,Bool.and_eq_true,decide_eq_true_eq] at walk
  have rounds := congrArg List.length walk.1.1
  rw [List.length_map] at rounds
  change s.chain.frames.length = 5 at rounds
  have h := ReturnWidth.tally_bound walk.2 (by simp [count])
  rw [rounds,List.length_map] at h
  change (report bytes s q).hashCalls + 10 ≤ 5993 at bound
  exact ⟨by omega,h.2.1⟩

def operands (root bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) : Args :=
  let t := VerifierReport.tally q.queries.length s.chain.frames
  ⟨root,bytes,s.chain.terminal.length,2*q.queries.length+1,2*FrontierCount.hashes 23 q.queries+1,
    t.1,t.2.1,t.2.2⟩

theorem exact_report (root bytes : Nat) (s : VerifierLog.Attempt Extension) (q : Receipt) :
    expected (operands root bytes s q) = report bytes s q := rfl

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)

abbrev attempt := ByteVerifier.attempt v (pub p h) (request p a) log

theorem widths {root : Nat} {q : Receipt}
    (ok : Implementation.decision v p h a log = some (root,q)) :
    ReturnWidth.Fits root a.bytes.length (attempt v p h a log) q ∧
      (report a.bytes.length (attempt v p h a log) q).hashCalls ≤ 5983 := by
  rw [Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
  change ByteVerifier.decideFrame v (pub p h) (request p a) log = some (root,q) at ok
  have chk : DeepEndToEnd.verifyAttempt (attempt v p h a log) log = some q := by
    rw [attempt,ByteVerifier.equivalent,ok]
    rfl
  obtain ⟨hashes,folds⟩ := work a.bytes.length chk
  obtain ⟨width,size⟩ := ReturnWidth.wire v _ _ _ ok
  refine ⟨ReturnWidth.bounded _ _ _ _ width size hashes ?_ folds,hashes⟩
  unfold ByteVerifier.decideFrame at ok
  obtain ⟨d,read,_⟩ := Option.bind_eq_some_iff.mp ok
  simp only [report,attempt,ByteVerifier.attempt,read]
  exact List.length_ofFn (f := d.terminal)

end
end Fastpq.Security.ReportBounds
