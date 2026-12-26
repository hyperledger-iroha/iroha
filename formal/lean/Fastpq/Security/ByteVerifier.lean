import Fastpq.Security.NoritoProof
import Fastpq.Security.VerifierPolicy
import Fastpq.Security.VerifierDecision

/-! Byte submissions for both Appendix C oracle experiments. The public
relation supplies the context label for its absorbed prefix. Resource
counters belong to the enclosing decode scope. The digest registers are
the outputs of the hash calls, checked against their ordered log. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn for_relation(

namespace Fastpq.Security.ByteVerifier
open FieldRealization FixedAirInputs VerifierSchedule ProofArrays
open FrameBinding (labels)
open DeepEndToEnd (verifyAttempt)
noncomputable section

structure Request where
  bytes : List UInt8
  relation : VerifierPolicy.Relation
  policy : VerifierPolicy.Limits
  context : Nat
  registers : Registers
  scheduler : TraceCalls.Scheduler
  /-- Cumulative allocation charge of the decode, including canonical re-encoding. -/
  charge : Nat
  /-- Available budget from the surrounding Norito scopes. -/
  remaining : Nat

def admitted (r : Request) :=
  VerifierPolicy.preflight 64 r.relation r.policy r.bytes.length &&
    decide (r.charge ≤ min r.remaining (min r.policy.allocation 8388608))

def read (r : Request) : Option DeepProof :=
  if admitted r then NoritoProof.decode r.policy.proof r.bytes else none

theorem canonical (r : Request) (d : DeepProof) :
    read r = some d ↔ admitted r = true ∧ r.bytes = NoritoProof.encode d ∧
      preflight d = true ∧ NoritoProof.limits r.policy.proof d = true := by
  unfold read
  split <;> simp_all only [NoritoProof.exact,Bool.false_eq_true,
    false_and,true_and,reduceCtorEq]

def load (r : Request) (d : DeepProof) := input d r.context r.registers r.scheduler

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (r : Request) (log : Oracle.Table)

/-- The decision retains exactly the verified row root. A receipt is
ghost state recording the successful path used in the soundness proof. -/
def decideFrame : Option (Nat × Receipt) := do
  let d ← read r
  let q ← VerifierDecision.run v pub (load r d) log
  return (d.rowRoot,q)

theorem characterization (root : Nat) (q : Receipt) :
    decideFrame v pub r log = some (root,q) ↔
    ∃ d : DeepProof, (admitted r = true ∧ r.bytes = NoritoProof.encode d ∧ preflight d = true ∧
      NoritoProof.limits r.policy.proof d = true) ∧ d.rowRoot = root ∧
      verifyAttempt (VerifierTrace.attempt v labels pub (load r d) log) log = some q := by
  simp only [decideFrame,bind,Option.bind_eq_some_iff,canonical,VerifierDecision.exact_decision,
    pure,Option.some.injEq,Prod.mk.injEq]
  constructor
  · rintro ⟨d,h,a,ok,e,rfl⟩
    exact ⟨d,h,e,ok⟩
  · rintro ⟨d,h,e,ok⟩
    exact ⟨d,h,q,ok,e,rfl⟩

theorem accepted {root : Nat} {q : Receipt} (typed : Typed log)
    (ok : decideFrame v pub r log = some (root,q)) :
    ∃ d : DeepProof, read r = some d ∧ r.bytes = NoritoProof.encode d ∧ d.rowRoot = root ∧
      Exact d (load r d) ∧ q.queries = positions d ∧ log.length ≤ 5993 ∧
      DeepEndToEnd.Logged v (DeepWire.keys labels) DeepPayload.decoders pub
        (VerifierTrace.attempt v labels pub (load r d) log) q log := by
  obtain ⟨d,h,e,valid⟩ := (characterization v pub r log root q).mp ok
  have ev := VerifierDecision.evidence v pub (load r d) log typed
    ((VerifierDecision.exact_decision _ _ _ _).trans valid)
  exact ⟨d,(canonical r d).mpr h,h.2.1,e,arrays _ _ _ _ h.2.2.1,
    plans_for _ _ _ _ typed valid,ev.2,ev.1⟩

/-- A failed decode must never win, for any copied table. The failure
state has no opening operations and its owner gate always rejects. -/
private def failure (ctx : Nat) : VerifierLog.Attempt Extension :=
  let t : VerifierLog.Tree := ⟨fun _ _ => 0,fun _ => 0,fun _ _ => 0⟩
  ⟨ctx,⟨0,0,0,fun _ => 0⟩,⟨fun _ => false,false,fun _ _ => false,false,
    fun _ _ _ _ _ => false⟩,⟨fun _ => 0,[],[],false⟩,⟨t,t,t,fun _ => t⟩⟩

theorem rejected (ctx : Nat) : verifyAttempt (failure ctx) log = none := by
  unfold verifyAttempt verify
  simp only [bind]
  dsimp only [failure]
  cases program.foldlM (advance ctx log ⟨0,0,0,fun _ => 0⟩) (Cursor.mk [] []) <;> simp only [Option.bind_none,Option.bind_some]
  next s =>
    cases lookup log (OracleStep.draw ctx s.links) <;> simp only [Option.bind_none,Option.bind_some]
    next y =>
      unfold finish
      split <;> try rfl
      unfold gate
      split <;> rfl

def attempt : VerifierLog.Attempt Extension :=
  match read r with
  | some d => VerifierTrace.attempt v labels pub (load r d) log
  | none => failure r.context

theorem equivalent : verifyAttempt (attempt v pub r log) log =
    (decideFrame v pub r log).map Prod.snd := by
  unfold attempt decideFrame
  cases read r with
  | none => exact rejected log _
  | some d =>
    simp only [bind,Option.bind_some,VerifierDecision.exact_decision]
    cases verifyAttempt (VerifierTrace.attempt v labels pub (load r d) log) log <;> rfl

theorem logged (typed : Typed log) {q : Receipt}
    (ok : verifyAttempt (attempt v pub r log) log = some q) :
    DeepEndToEnd.Logged v (DeepWire.keys labels) DeepPayload.decoders pub
      (attempt v pub r log) q log := by
  unfold attempt at ok ⊢
  split at ok
  · exact VerifierTrace.logged v labels pub _ typed ok
  · rw [rejected] at ok
    contradiction

def calls (table : Oracle.Table) : Oracle.Table :=
  match read r with
  | none => []
  | some d => VerifierTrace.calls v labels pub (load r d) table

theorem subset (table : Oracle.Table) : calls v pub r table ⊆ table := by
  unfold calls
  split
  · exact List.nil_subset _
  · exact VerifierTrace.submitted _ _ _ _ _

def host (submit : Nat → Oracle.Table → Request) :
    ReceiptGame.Host v (DeepWire.keys labels) DeepPayload.decoders pub where
  attempt w d := attempt v pub (submit w d) (calls v pub (submit w d) d)
  calls w d := calls v pub (submit w d) d
  submitted w d := subset v pub (submit w d) d
  typed w d hd _ h := logged v pub (submit w d) _
    (fun cell hc => hd cell (subset v pub (submit w d) d hc)) h

theorem classical (submit : Nat → Oracle.Table → Request) (player : ReceiptGame.Player (2^40)) :
    Game.prob (ReceiptGame.run v (DeepWire.keys labels) DeepPayload.decoders pub
      (host v pub submit) player []) < 1/2^157 :=
  ReceiptGame.example_bound _ _ _ _ _ _

end
end Fastpq.Security.ByteVerifier
