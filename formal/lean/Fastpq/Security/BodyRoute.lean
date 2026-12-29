import Fastpq.Security.BodyDecision

/-! Execute the linked wrapper with the inner arm64 control projection.
Typed operations supply data and error payloads. A missing payload or an
overflow trap cannot produce a caller result or a notification. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.BodyRoute
open BodyMachine BodyImage BodyDecision MirTranslation MirTranslation.Extract
open Native FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (pub)
open Implementation (Submission request wire)
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 3000000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)

def route (c : Nat → Bool) : Bool :=
  let w := wire p a
  let d := decodeFrame a.env w
  let check := d.any fun proof =>
    let x := ByteVerifier.load (request p a) proof
    interpret boundBase boundWords (checked (boundInputs v (pub p h) x log) c) == some true
  let decoded := interpret decodedBase decodedWords (fun
    | .binding, _ => VerifierPolicy.envelope w.relation | .bound, _ => check | _, _ => false) == some true
  interpret closureBase closureWords (fun
    | .policy, _ => Implementation.admission w | .decoder, _ => d.isSome
    | .decoded, _ => decoded | _, _ => false) == some true

theorem route_eq (c : Nat → Bool) :
    route v p h a log c = (Codegen.mir v p h a log && fits c) := by
  simp only [route,closure_match,decoded_match,bound_success,Codegen.mir,bit,
    frame_run,committed_run,body_run,decoded_run,(wrappers _).1,(wrappers _).2.1,
    (wrappers _).2.2.1,(wrappers _).2.2.2]
  cases decodeFrame a.env (wire p a) <;>
    simp [Bool.and_assoc]

def flags : Codegen.Outcome RustLib.Failure → Nat → Bool
  | .ok (_,w) => checks w
  | .error _ => fun _ => true

/-- The branch computation selects the tag. Attach the corresponding
typed payload only when available. There is no fallback error value. -/
def select (tag : Bool) (payload : Codegen.Outcome RustLib.Failure) :
    Option (Codegen.Outcome RustLib.Failure) :=
  match tag,payload with
  | true,.ok data => some (.ok data)
  | false,.error e => some (.error e)
  | _,_ => none

def body (limits : VerifierPolicy.Limits) :=
  let data := Codegen.closure v p h a log limits
  select (route v p h {a with policy := limits} log (flags data)) data

theorem body_eq (limits : VerifierPolicy.Limits) :
    body v p h a log limits =
      let data := Codegen.closure v p h a log limits
      if fits (flags data) then some data else none := by
  simp only [body,route_eq,Codegen.mir_eq,← RustLib.body_eq,Codegen.closure]
  exact (show ∀ (result : (Nat × Receipt) → Nat × VerifierReport.Work)
      (z : Except RustLib.Failure (Nat × Receipt)),
      select (z.toOption.isSome && fits (flags (z.map result))) (z.map result) =
        (if fits (flags (z.map result)) then some (z.map result) else none) from by
    intro result z
    cases z with
    | error => rfl
    | ok pair =>
      change select (true && fits (flags (.ok (result pair)))) (.ok (result pair)) =
        (if fits (flags (.ok (result pair))) then some (.ok (result pair)) else none)
      cases fits (flags (.ok (result pair))) <;> rfl) _ _

theorem safe (limits : VerifierPolicy.Limits) (typed : Typed log) :
    fits (flags (Codegen.closure v p h a log limits)) = true := by
  let b := {a with policy := limits}
  change fits (flags ((RustLib.body v log p h b).map (Codegen.result v p h b log))) = true
  cases eq : RustLib.body v log p h b with
  | error => rfl
  | ok pair =>
    obtain ⟨root,q⟩ := pair
    have ok := congrArg Except.toOption eq
    rw [RustLib.body_eq,Implementation.decision_eq,NoritoScope.decision,CompiledVerifier.decision] at ok
    exact BodyDecision.measured v (pub p h) (request p b) log typed (root:=root) (q:=q) ok

open Link.LoadedImage (trace)
variable (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (r : Abi.Relation) (offset : UInt64)

def execute : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace r offset false | none
  let limit ← Codegen.decodeInputs l args
  let value ← body v p h a log limit
  let slots := Codegen.pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace r offset value.toOption.isNone | none
  guard (args == again)
  let observed ← Codegen.event slots report
  let returned ← result.mapM (Codegen.resolve slots)
  return (returned,f observed)

def normal := fits (flags (Codegen.closure v p h a log (Codegen.policy l)))

theorem output :
    execute v p h a log l raw f r offset =
      if normal v p h a log l then
        Link.LoadedImage.execute r offset l (Codegen.closure v p h a log) raw f
      else none := by
  unfold execute Link.LoadedImage.execute normal
  simp only [Link.LoadedImage.trace_eq,Link.Live.trace_eq,Link.program_eq,Codegen.lowered,
    bind,Option.bind_some,Codegen.limits_exact,body_eq]
  cases fits (flags (Codegen.closure v p h a log (Codegen.policy l))) <;> rfl

theorem returned (typed : Typed log) :
    execute v p h a log l raw f r offset =
      let data := Codegen.closure v p h a log (Codegen.policy l)
      some (Codegen.pack raw data,f (Codegen.report data)) := by
  rw [output,normal,safe v p h a log _ typed,if_pos rfl,Link.LoadedImage.returned]

def accepts :=
  (((execute v p h a log l raw f r offset).map fun z =>
    (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

theorem accepts_iff :
    accepts v p h a log l raw f r offset = true ↔
      Link.LoadedImage.accepts v p h a log l raw f r offset = true ∧ normal v p h a log l = true := by
  rw [accepts,output,Link.LoadedImage.accepts]
  cases normal v p h a log l <;> simp

theorem mir_agreement (typed : Typed log) :
    accepts v p h a log l raw f r offset = Codegen.mir v p h (Codegen.submitted a l) log := by
  rw [← Link.LoadedImage.mir_agreement v p h a log l raw f r offset,accepts,output,
    normal,safe v p h a log _ typed,if_pos rfl]
  rfl

end
end Fastpq.Security.BodyRoute
