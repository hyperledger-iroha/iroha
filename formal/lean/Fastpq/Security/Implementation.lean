import Fastpq.Security.MirCodec
import Fastpq.Security.MirTranscript
import Fastpq.Security.StatementVerifier
import Fastpq.Security.CoherentPrivacy

/-! Compose the q77 normal-return programs with statement binding,
resource accounting, the transcript, and the two acceptance games.
A submission carries neither an oracle context ID nor a proposed charge.
The outcome uses the same decoded row root and receipt as the callback.
The observer in the privacy experiment is a separate circuit. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn for_relation(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.Implementation
open FieldRealization FixedAirInputs VerifierSchedule MirTranslation MirTranslation.Blocks
open NoritoProof (Bytes)
open StatementVerifier (Program pub Satisfiable)
open ProofArrays (DeepProof)

noncomputable section
set_option maxRecDepth 4096
set_option maxHeartbeats 1600000

structure Submission where
  source : StatementBinding.Source
  bytes : Bytes
  policy : VerifierPolicy.Limits
  registers : ProofArrays.Registers
  scheduler : TraceCalls.Scheduler
  env : NoritoScope.Environment

variable (v : Verifier.Profile Base Extension) (p : Bytes) (h : Program)
  (a : Submission) (log : Oracle.Table)

def wire : NoritoScope.Submission :=
  ⟨a.bytes,StatementVerifier.relation a.source,a.policy,StatementBinding.label p a.source,
    a.registers,a.scheduler⟩

def request := NoritoScope.request a.env (wire p a)

def admission (s : NoritoScope.Submission) :=
  VerifierPolicy.preflight 64 s.relation s.policy s.bytes.length

/-- The Result tag passes through the wrapper, the observer and the
decoded proof's binding check. Only the entry point reads the outer cap. -/
def route (allowed bound : Bool) (d : Option DeepProof) (test : DeepProof → Bool) :=
  let decoded := bit decodedCode fun
    | .binding => bound | .bound => d.any test | _ => false
  let body := bit bodyCode fun
    | .policy => allowed | .decoder => d.isSome | .decoded => decoded | _ => false
  let notified := bit committedCode fun | .callbackBody => body | _ => false
  bit frameCode fun | .enter => notified | _ => false

theorem route_eq (allowed bound : Bool) (d : Option DeepProof) (test : DeepProof → Bool) :
    route allowed bound d test = (allowed && bound && d.any test) := by
  have eq (b : Bool) : (some b == some true) = b := by cases b <;> rfl
  simp only [route,bit,(wrappers _).1,(wrappers _).2.1,(wrappers _).2.2.1,
    (wrappers _).2.2.2,eq]
  cases d <;> simp [Option.any,Bool.and_assoc]

def gate (d : DeepProof) :=
  let x := ByteVerifier.load (request p a) d
  start boundCode (boundInputs v (pub p h) x log) == some true

/-- The projected machine reads the receipt only on the success edge. -/
def decision : Option (Nat × Receipt) :=
  let s := wire p a
  let d := decodeFrame a.env s
  if route (admission s) (VerifierPolicy.envelope s.relation) d (gate v p h a log)
  then d.map fun proof => (proof.rowRoot,VerifierTrace.receipt
    (ByteVerifier.load (request p a) proof) log)
  else none

theorem root_receipt (d : DeepProof) :
    let x := ByteVerifier.load (request p a) d
    (if gate v p h a log d then some (d.rowRoot,VerifierTrace.receipt x log) else none) =
      (VerifierDecision.run v (pub p h) x log).map (fun q => (d.rowRoot,q)) := by
  simp only [gate,bound_inputs]
  unfold VerifierDecision.run VerifierTrace.receipt
  cases VerifierTrace.transcript (ByteVerifier.load (request p a) d) log with
  | none => rfl
  | some q =>
    simp only [bind,Option.bind_some]
    rcases Option.eq_none_or_eq_some (VerifierDecision.post v (pub p h)
      (ByteVerifier.load (request p a) d) log q) with hc | ⟨c,hc⟩
    · simp [hc]
    · by_cases pass : c.pass = true <;> simp [hc,pass]

theorem decision_eq :
    decision v p h a log = NoritoScope.verify a.env (wire p a) v (pub p h) log := by
  simp only [decision,route_eq,decode_frame,NoritoScope.verify,NoritoScope.read,admission]
  cases check : VerifierPolicy.preflight 64 (wire p a).relation (wire p a).policy
    (wire p a).bytes.length with
  | false => rfl
  | true =>
    have ok := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp check).1).2
    simp only [ok,Bool.true_and,if_true]
    cases NoritoScope.decode a.env (wire p a) with
    | none => rfl
    | some d =>
      simp only [Option.any,Option.map_some,bind,Option.bind_some]
      rw [root_receipt]
      exact (show ∀ q : Option Receipt, q.map (fun t => (d.rowRoot,t)) =
        q.bind (fun t => pure (d.rowRoot,t)) by intro q; cases q <;> rfl) _

/-- Model the borrow by a shared immutable value. Map the work on
success, erase the error on failure, and return the original Result. -/
def observe {ε σ : Type} (f : VerifierReport.Event → σ) (r : Except ε (Nat × Receipt)) :=
  let work := r.map (fun z => VerifierReport.report a.bytes.length
    (ByteVerifier.attempt v (pub p h) (request p a) log) z.2)
  let event := match work.mapError (fun _ => ()) with
    | .ok w => VerifierReport.Event.completed w
    | .error _ => VerifierReport.Event.rejected
  (r.toOption,f event)

theorem observe_eq {ε σ : Type} (f : VerifierReport.Event → σ) (r : Except ε (Nat × Receipt)) :
    observe v p h a log f r =
      VerifierReport.notify v (pub p h) (request p a) log f r.toOption := by
  cases r with
  | error => rfl
  | ok z => cases z; rfl

def returned {σ : Type} (f : VerifierReport.Event → σ) :=
  observe v p h a log f (match decision v p h a log with
    | some z => .ok z
    | none => .error ())

theorem correspondence {σ : Type} (f : VerifierReport.Event → σ) :
    returned v p h a log f = CompiledVerifier.verifyCommitted v (pub p h) (request p a) log f := by
  rw [returned,observe_eq,decision_eq,NoritoScope.decision]
  unfold CompiledVerifier.verifyCommitted request
  cases CompiledVerifier.body v (pub p h) (NoritoScope.request a.env (wire p a)) log <;> rfl

theorem toGame {σ : Type} (f : VerifierReport.Event → σ) :
    (returned v p h a log f).1.map Prod.snd =
      DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v (pub p h) (request p a) log) log := by
  rw [correspondence,CompiledVerifier.toGame]

theorem classical_win {σ : Type} (f : VerifierReport.Event → σ)
    (submit : Nat → Oracle.Table → Submission) (w : Nat) (table : Oracle.Table) :
    ReceiptGame.wins v (DeepWire.keys FrameBinding.labels) DeepPayload.decoders (pub p h)
      (ByteVerifier.host v (pub p h) fun i t => request p (submit i t)) w table ↔
    let input := submit w table
    let calls := ByteVerifier.calls v (pub p h) (request p input) table
    ¬ Satisfiable v h input.source.fixed.statement ∧
      (returned v p h input calls f).1.isSome := by
  rw [CompiledVerifier.classical_win _ _ f]
  dsimp only
  rw [correspondence]
  exact and_congr (not_congr (StatementVerifier.predicate v p h _)) Iff.rfl

theorem quantum_event {σ : Type} (f : VerifierReport.Event → σ)
    (submit : Nat → Submission) (logs : Nat → Purified.Log alphabet) (w : Nat) :
    Purified.event v (VerifierLog.candidates (pub p h) fun i =>
      ByteVerifier.attempt v (pub p h) (request p (submit i)) (logs i).calls) logs w = true ↔
    ¬ Satisfiable v h (submit w).source.fixed.statement ∧
      (returned v p h (submit w) (logs w).calls f).1.isSome := by
  rw [correspondence,CompiledVerifier.quantum_event _ _ f (fun i => request p (submit i))]
  exact and_congr (not_congr (StatementVerifier.predicate v p h _)) Iff.rfl

end
end Fastpq.Security.Implementation
