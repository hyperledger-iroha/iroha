import Fastpq.Security.RustLibMir
import Fastpq.Security.Implementation

/-! Supply the register interpreter with q77 cursors, messages and
verifier results. The procedure returns the value from register zero.
Error labels identify the rejecting operation. Error text, allocation
failures, unwinding and observer side effects are outside this projection. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn fields(transcript:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.RustLib
open FieldRealization FixedAirInputs VerifierSchedule MirTranslation
open DecoderRefinement (Result)
open StatementVerifier (Program pub)
open Implementation (Submission wire request)
open ProofArrays (DeepProof)
noncomputable section

/-- The observer uses registers 11, 10 and 9. It leaves the original
Result in register 4 for the final move, including the error payload.
The outer frame forwards the same value to its caller. -/
theorem retained {A E : Type} (c : Calls A E) :
    execute .committed c = some (.result (c.call .callbackBody 0)) ∧
    execute .frame c = some (.result (c.call .enter 0)) := by
  exact ⟨rfl,rfl⟩

inductive Data where
  | cursor (c : Cursor)
  | message (m : Result)
  | fields (xs : List (List Nat))
  | checked
  | verified (root : Nat) (receipt : Receipt)

inductive Failure where
  | site (s : Site)
  | binding
  | exit (pc : Nat)

private def requireSite (s : Site) (b : Bool) : Except Failure Data :=
  if b then .ok .checked else .error (.site s)

private def getValue {A : Type} (s : Site) (f : A → Data) (r : Option A) :=
  okOr (Failure.site s) (r.map f)

private def challenge (s : Site) : Option Result → Except Failure Data
  | some .dummy => .ok (.message .dummy)
  | some (.fields xs) => .ok (.message (.fields xs))
  | some (.queries qs) => .ok (.message (.queries qs))
  | _ => .error (.site s)

private def query : Option Result → Bool
  | some (.queries _) => true
  | _ => false

private def message : Option Result → Bool
  | some .dummy | some (.fields _) | some (.queries _) => true
  | _ => false

private theorem requireSite_bit (s : Site) (b : Bool) :
    (requireSite s b).toOption.isSome = b := by cases b <;> rfl

private theorem getValue_bit {A : Type} (s : Site) (f : A → Data) (r : Option A) :
    (getValue s f r).toOption.isSome = r.isSome := by cases r <;> rfl

private theorem challenge_bit (s : Site) (r : Option Result) :
    (challenge s r).toOption.isSome = message r := by
  cases r with
  | none => rfl
  | some v => cases v <;> rfl

variable (v : Verifier.Profile Base Extension) (columns : Nat → PublicData Extension)
  (x : VerifierTrace.Input) (log : Oracle.Table)

def boundCalls (root : Nat) : Calls Data Failure :=
  let checks := (VerifierTrace.transcript x log).bind (VerifierDecision.post v columns x log)
  { call := fun s i => match s with
      | .first => challenge .first (messageAt x log 0)
      | .row => getValue .row .cursor (cursorAt x log 1)
      | .alpha => getValue .alpha .fields ((messageAt x log 1).bind (unpack 923))
      | .quotient => getValue .quotient .cursor (cursorAt x log 2)
      | .z => getValue .z .fields ((messageAt x log 2).bind (unpack 1))
      | .answers => getValue .answers .cursor (cursorAt x log 3)
      | .lambda => getValue .lambda .fields ((messageAt x log 3).bind (unpack 1))
      | .root => getValue .root .cursor (cursorAt x log (3+i))
      | .beta => getValue .beta .fields ((messageAt x log (3+i)).bind (unpack 1))
      | .last => getValue .last .cursor (cursorAt x log 9)
      | .challenge => challenge .challenge (queryAt x log)
      | .plans => requireSite .plans (checks.elim false (·.plans))
      | .geometry => requireSite .geometry (checks.elim false (·.geometry))
      | .ood => requireSite .ood (checks.elim false (·.ood))
      | .authenticate => requireSite .authenticate (checks.elim false (·.authenticate))
      | .chains => requireSite .chains (checks.elim false (·.chains))
      | _ => .error (.site s)
    slice := none
    ne := fun
      | .dummy => !((messageAt x log 0).bind (unpack 0)).isSome
      | _ => true
    compare := fun s _ => match s with
      | .queries => query (queryAt x log)
      | _ => false
    convert := fun _ => .binding
    work := id
    erase := id
    failure := .exit
    success := fun _ => .verified root (VerifierTrace.receipt x log) }

set_option maxHeartbeats 2500000 in
set_option maxRecDepth 4096 in
theorem bound_observed (root : Nat) :
    observed .bound (boundCalls v columns x log root) = boundInputs v columns x log := by
  funext s i
  cases s with
  | first => exact challenge_bit .first (messageAt x log 0)
  | dummy => exact Bool.not_not _
  | row => exact getValue_bit .row .cursor (cursorAt x log 1)
  | alpha => exact getValue_bit .alpha .fields ((messageAt x log 1).bind (unpack 923))
  | quotient => exact getValue_bit .quotient .cursor (cursorAt x log 2)
  | z => exact getValue_bit .z .fields ((messageAt x log 2).bind (unpack 1))
  | answers => exact getValue_bit .answers .cursor (cursorAt x log 3)
  | lambda => exact getValue_bit .lambda .fields ((messageAt x log 3).bind (unpack 1))
  | root => exact getValue_bit .root .cursor (cursorAt x log (3+i))
  | beta => exact getValue_bit .beta .fields ((messageAt x log (3+i)).bind (unpack 1))
  | last => exact getValue_bit .last .cursor (cursorAt x log 9)
  | challenge => exact challenge_bit .challenge (queryAt x log)
  | plans => exact requireSite_bit .plans _
  | geometry => exact requireSite_bit .geometry _
  | ood => exact requireSite_bit .ood _
  | authenticate => exact requireSite_bit .authenticate _
  | chains => exact requireSite_bit .chains _
  | _ => rfl

def bound (root : Nat) : Option (Nat × Receipt) :=
  match payload (execute .bound (boundCalls v columns x log root)) with
  | some (.verified r q) => some (r,q)
  | _ => none

theorem root_receipt (root : Nat) :
    bound v columns x log root =
      (VerifierDecision.run v columns x log).map (fun q => (root,q)) := by
  rw [bound,verified_payload _ (.verified root (VerifierTrace.receipt x log)) (by intro; rfl),
    bound_observed,bound_inputs]
  unfold VerifierDecision.run VerifierTrace.receipt
  cases VerifierTrace.transcript x log with
  | none => rfl
  | some q =>
    simp only [bind,Option.bind_some]
    rcases Option.eq_none_or_eq_some (VerifierDecision.post v columns x log q)
      with hs | ⟨checks,hs⟩
    · simp [hs]
    · by_cases ok : checks.pass = true <;> simp [hs,ok]

variable (p : NoritoProof.Bytes) (h : Program) (a : Submission)

/-- Body of verify_committed, including the two question marks and
verify_decoded's binding conversion. Data from the successful parse
and context flow into the register machine. -/
def body : Except Failure (Nat × Receipt) :=
  let w := wire p a
  question (requireSite .policy (Implementation.admission w)) id fun _ =>
    question (okOr (.site .decoder) (decodeFrame a.env w)) id fun d =>
      let binding : Except Failure Nat :=
        if VerifierPolicy.envelope w.relation then .ok w.context else .error (.site .binding)
      question (binding.mapError (fun _ => Failure.binding)) id fun context =>
        let input := ProofArrays.input d context w.registers w.scheduler
        okOr (.site .bound) (bound v (pub p h) input log d.rowRoot)

theorem body_eq :
    (body v log p h a).toOption = Implementation.decision v p h a log := by
  rw [Implementation.decision_eq]
  simp only [body,question_option,okOr_option,decode_frame,Implementation.admission,
    NoritoScope.verify,NoritoScope.read,requireSite]
  by_cases check : VerifierPolicy.preflight 64 (wire p a).relation (wire p a).policy
      (wire p a).bytes.length = true
  · have ok := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp check).1).2
    simp only [ok,check,if_true,Except.toOption,Except.mapError,bind,Option.bind_some,root_receipt]
    apply congrArg (Option.bind _)
    funext d
    cases VerifierDecision.run v (pub p h)
      (ProofArrays.input d (wire p a).context (wire p a).registers (wire p a).scheduler) log <;> rfl
  · simp [check,Except.toOption]

/-- The observer sees a transformation of the borrowed result. The
returned value still carries the original error or verified row root. -/
def committed {σ : Type} (f : VerifierReport.Event → σ) :=
  let result := body v log p h a
  let work := (asRef result).map (fun r => VerifierReport.report a.bytes.length
    (ByteVerifier.attempt v (pub p h) (request p a) log) r.2)
  let event := match work.mapError (fun _ => ()) with
    | .ok w => VerifierReport.Event.completed w
    | .error _ => VerifierReport.Event.rejected
  (result, f event)

theorem original {σ : Type} (f : VerifierReport.Event → σ) :
    (committed v log p h a f).1 = body v log p h a := rfl

theorem correspondence {σ : Type} (f : VerifierReport.Event → σ) :
    let observedResult := committed v log p h a f
    (observedResult.1.toOption,observedResult.2) = Implementation.returned v p h a log f := by
  unfold committed Implementation.returned
  rw [← body_eq]
  cases body v log p h a with
  | error e => rfl
  | ok r => cases r; rfl

theorem toGame {σ : Type} (f : VerifierReport.Event → σ) :
    (committed v log p h a f).1.toOption.map Prod.snd =
      DeepEndToEnd.verifyAttempt (ByteVerifier.attempt v (pub p h) (request p a) log) log := by
  have ret := congrArg Prod.fst (correspondence v log p h a f)
  rw [← Implementation.toGame _ _ _ _ _ f]
  exact congrArg (Option.map Prod.snd) ret

end
end Fastpq.Security.RustLib
