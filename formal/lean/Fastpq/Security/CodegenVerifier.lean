import Fastpq.Security.CodegenResult
import Fastpq.Security.MirCapture
import Fastpq.Security.RustLibVerifier

/-! From the machine's call boundary to the FASTPQ verifier. The closure
is interpreted by the typed Rust model on the actual recovered arguments.
Only its row root and work occupy a successful Result. The receipt is
proof data, with no slot in the native output. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(

namespace Fastpq.Security.Codegen
open Native FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (pub)
open Implementation (Submission request wire)
open MirTranslation.Extract
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 2500000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)

def result (pair : Nat × Receipt) :=
  (pair.1,VerifierReport.report a.bytes.length
    (ByteVerifier.attempt v (pub p h) (request p a) log) pair.2)

def submitted (l : Segment) : Submission := {a with policy := policy l}

def closure (limits : VerifierPolicy.Limits) : Outcome RustLib.Failure :=
  let s := {a with policy := limits}
  (RustLib.body v log p h s).map (result v p h s log)

variable (l : Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ)

/-- Set the policy from the caller's VerifyLimits, even when the embedded
policy in the template submission differs. -/
def machine (code : Program) :=
  execute code l (closure v p h a log) raw f

theorem returned (r : Abi.Relation) :
    machine v p h a log l raw f (image r) =
      let s := submitted a l
      let z := RustLib.committed v log p h s f
      some (pack raw (z.1.map (result v p h s log)),z.2) := by
  rw [machine,call_return]
  change some (pack raw ((RustLib.body v log p h (submitted a l)).map _),
      f (report ((RustLib.body v log p h (submitted a l)).map _))) = _
  unfold RustLib.committed
  dsimp only
  cases RustLib.body v log p h (submitted a l) with
  | error => rfl
  | ok x => cases x; rfl

/-- Recovery of the four little-endian words needs the full wire width.
This follows from decoding the canonical frame, even for an untyped log. -/
theorem root_width {root : Nat} {q : Receipt}
    (ok : (RustLib.committed v log p h a f).1 = .ok (root,q)) : root < 256^32 := by
  have accepted : (Implementation.returned v p h a log f).1 = some (root,q) := by
    rw [← RustLib.correspondence]
    dsimp only
    rw [ok]
    rfl
  rw [Implementation.correspondence,CompiledVerifier.returned] at accepted
  obtain ⟨d,⟨_,_,_,limits⟩,same,_⟩ := (ByteVerifier.characterization _ _ _ _ _ _).mp accepted
  have valid : NoritoProof.payload.valid d = true := (Bool.and_eq_true_iff.mp limits).2
  have rootField : NoritoProof.digest.field.valid d.rowRoot = true :=
    (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp valid).1).1
  rw [← same]
  change (decide ((NoritoProof.digest.put d.rowRoot).length < 128^3) && decide (d.rowRoot < 256^32)) = true at rootField
  exact of_decide_eq_true (Bool.and_eq_true_iff.mp rootField).2

def publicReturn (code : Program) :=
  (machine v p h a log l raw f code).map fun z => (unpack z.1,z.2)

theorem refinement (r : Abi.Relation) :
    publicReturn v p h a log l raw f (image r) =
      let s := submitted a l
      let z := Implementation.returned v p h s log f
      some (z.1.map (result v p h s log),z.2) := by
  rw [publicReturn,returned]
  dsimp only
  rw [← RustLib.correspondence]
  dsimp only
  cases eq : (RustLib.committed v log p h (submitted a l) f).1 with
  | error => rfl
  | ok x =>
    obtain ⟨root,q⟩ := x
    have width := root_width _ _ _ _ _ _ eq
    simp only [Except.map,Except.toOption,Option.map_some,result,recover raw root _ width]

def accepts (code : Program) : Bool :=
  ((publicReturn v p h a log l raw f code).bind Prod.fst).isSome

theorem accepts_iff (r : Abi.Relation) :
    accepts v p h a log l raw f (image r) = true ↔
      ∃ root receipt, (RustLib.committed v log p h (submitted a l) f).1 = .ok (root,receipt) := by
  rw [accepts,refinement]
  dsimp only
  rw [← RustLib.correspondence]
  dsimp only
  cases (RustLib.committed v log p h (submitted a l) f).1 with
  | error => simp [Except.toOption]
  | ok x => cases x; simp [Except.toOption]

theorem toGame (r : Abi.Relation) :
    accepts v p h a log l raw f (image r) =
      (DeepEndToEnd.verifyAttempt
        (ByteVerifier.attempt v (pub p h) (request p (submitted a l)) log) log).isSome := by
  rw [accepts,refinement,← Implementation.toGame v p h (submitted a l) log f]
  dsimp only
  cases (Implementation.returned v p h (submitted a l) log f).1 <;> rfl

/-- Read both wrappers and the verification routing from the compiler's
captured MIR, retaining the actual admission, decoder and transcript inputs. -/
def mir : Bool :=
  let w := wire p a
  let d := MirTranslation.decodeFrame a.env w
  let check := d.any fun proof =>
    let x := ByteVerifier.load (request p a) proof
    MirTranslation.start (extracted .bound boundText)
      (MirTranslation.boundInputs v (pub p h) x log) == some true
  let decoded := MirTranslation.bit (extracted .decoded decodedText) fun
    | .binding => VerifierPolicy.envelope w.relation | .bound => check | _ => false
  let body := MirTranslation.bit (extracted .body bodyText) fun
    | .policy => Implementation.admission w | .decoder => d.isSome | .decoded => decoded | _ => false
  let notified := MirTranslation.bit (extracted .committed committedText) fun
    | .callbackBody => body | _ => false
  MirTranslation.bit (extracted .frame frameText) fun | .enter => notified | _ => false

theorem mir_eq : mir v p h a log = (Implementation.decision v p h a log).isSome := by
  have hm : mir v p h a log =
      Implementation.route (Implementation.admission (wire p a))
        (VerifierPolicy.envelope (wire p a).relation)
        (MirTranslation.decodeFrame a.env (wire p a)) (Implementation.gate v p h a log) := by
    simp only [mir,Implementation.route,MirTranslation.bit,
      frame_run,committed_run,body_run,decoded_run,bound_run]
    rfl
  rw [hm,Implementation.decision,Implementation.route_eq]
  cases MirTranslation.decodeFrame a.env (wire p a) with
  | none => simp
  | some proof => split <;> simp_all

theorem translation (r : Abi.Relation) :
    accepts v p h a log l raw f (image r) = mir v p h (submitted a l) log := by
  rw [accepts,refinement,mir_eq]
  dsimp only
  have eq : (Implementation.returned v p h (submitted a l) log f).1 =
      Implementation.decision v p h (submitted a l) log := by
    rw [← RustLib.correspondence]
    dsimp only
    rw [RustLib.original,RustLib.body_eq]
  rw [eq]
  cases Implementation.decision v p h (submitted a l) log <;> rfl

end
end Fastpq.Security.Codegen
