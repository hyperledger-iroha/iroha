import Fastpq.Security.NativePayment
import Fastpq.Security.ReportBounds

/-! Connect the inner branch decision and the linked report instructions
to the loaded caller. The control projection first determines whether the
walk reached the reporting code. Its five carry tests are then executed on
the actual work operands. Typed failures still provide the error payload. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.ReportVerifier
open Native FieldRealization FixedAirInputs VerifierSchedule ReportBounds
open Implementation (Submission request wire)
open Link.LoadedImage (trace)
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 3000000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)

def routed : Option (Nat × Receipt) :=
  let d := MirTranslation.decodeFrame a.env (wire p a)
  if BodyRoute.route v p h a log (fun _ => true) then
    d.map fun proof => (proof.rowRoot,VerifierTrace.receipt (ByteVerifier.load (request p a) proof) log)
  else none

theorem routed_eq : routed v p h a log = Implementation.decision v p h a log := by
  simp only [routed,BodyRoute.route_eq,Codegen.mir_eq,BodyDecision.fits,Bool.and_true]
  unfold Implementation.decision
  dsimp only
  split <;> cases MirTranslation.decodeFrame a.env (wire p a) <;> rfl

variable (raw : RustLib.Failure → Fin 13 → Nat) (r : Abi.Relation)

def input (root : Nat) (q : Receipt) :=
  operands root a.bytes.length (attempt v p h a log) q

def slots : Option (List Nat) :=
  match routed v p h a log with
  | some (row,q) => (ReportExecution.execute r (input v p h a log row q)).bind (·.returned)
  | none => match RustLib.body v log p h a with
    | .error e => some (Codegen.pack raw (.error e))
    | .ok _ => none

theorem continuation {root : Nat} {q : Receipt}
    (ok : Implementation.decision v p h a log = some (root,q)) :
    ReportExecution.execute r (input v p h a log root q) =
      some (ReportExecution.snapshot root (Codegen.result v p h a log (root,q)).2) := by
  have count := (widths v p h a log ok).2
  exact ReportExecution.returned r _ (Nat.lt_of_le_of_lt count (by decide : 5983 < 2^64))

theorem slots_eq :
    slots v p h a log raw r = some (Codegen.pack raw
      ((RustLib.body v log p h a).map (Codegen.result v p h a log))) := by
  rw [slots,routed_eq,← RustLib.body_eq]
  cases eq : RustLib.body v log p h a with
  | error => rfl
  | ok pair =>
    obtain ⟨root,q⟩ := pair
    have ok := congrArg Except.toOption eq
    rw [RustLib.body_eq] at ok
    dsimp only [Except.toOption]
    rw [continuation v p h a log r (root:=root) (q:=q) ok]
    rfl

theorem limited (limit : VerifierPolicy.Limits) :
    slots v p h {a with policy := limit} log raw r =
      some (Codegen.pack raw (Codegen.closure v p h a log limit)) :=
  slots_eq v p h _ log raw r

variable (l : Codegen.Segment) {σ : Type} (f : VerifierReport.Event → σ) (offset : UInt64)

def execute : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace r offset false | none
  let limit ← Codegen.decodeInputs l args
  let data ← slots v p h {a with policy := limit} log raw r
  let tag ← data.head?
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace r offset (tag != 0) | none
  guard (args == again)
  let observed ← Codegen.event data report
  let returned ← result.mapM (Codegen.resolve data)
  return (returned,f observed)

theorem output :
    execute v p h a log raw r l f offset =
      Link.LoadedImage.execute r offset l (Codegen.closure v p h a log) raw f := by
  unfold execute Link.LoadedImage.execute
  simp only [Link.LoadedImage.trace_eq,Link.Live.trace_eq,Link.program_eq,Codegen.lowered,
    bind,Option.bind_some,Codegen.limits_exact,limited]
  cases Codegen.closure v p h a log (Codegen.policy l) <;> rfl

def accepts :=
  (((execute v p h a log raw r l f offset).map fun z =>
    (Codegen.unpack z.1,z.2)).bind Prod.fst).isSome

theorem accepts_eq :
    accepts v p h a log raw r l f offset = Link.LoadedImage.accepts v p h a log l raw f r offset := by
  rw [accepts,output]
  rfl

theorem mir_agreement :
    accepts v p h a log raw r l f offset = Codegen.mir v p h (Codegen.submitted a l) log := by
  rw [accepts_eq,Link.LoadedImage.mir_agreement]

end
end Fastpq.Security.ReportVerifier
