import Fastpq.Security.LedgerExecution
import Fastpq.Security.RuntimeVec
import Fastpq.Security.CodegenVerifier
import Fastpq.Security.Linker

/-! Combine the linked wrappers, captured MIR and serial Norito storage
semantics. The linked program stops at external calls. The typed verifier
interprets the callback body. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/core.rs::fn try_decode_vec_with_capacity<

namespace Fastpq.Security.Link
open Native FieldRealization FixedAirInputs Implementation
open Fastpq.Security.Runtime Fastpq.Security.Runtime.Vec
noncomputable section
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

/-- The fast natural-number relocation evaluator agrees with the signed
instruction semantics on every aligned and representable displacement. -/
theorem displacement (pc dest : Nat) (aligned : ((dest : Int)-pc)%4=0)
    (lower : (pc : Int)-134217728 ≤ dest) (upper : (dest : Int) < pc+134217728) :
    patch pc dest = some (encode pc dest) ∧ branch pc (encode pc dest) = dest := by
  have hp : patch pc dest = some (encode pc dest) := by
    unfold patch encode
    dsimp
    rw [if_pos (by omega)]
    congr 1
    omega
  have hd := (correct hp).2
  refine ⟨hp,?_⟩
  unfold landing at hd
  unfold branch
  dsimp only at hd
  split <;> split at hd <;> omega

/-- Check the displacement range on the actual symbol table as well
as comparing the encoded instruction words. -/
def fits (s : Slot) : Bool :=
  (fixups s).all fun row =>
    let pc := address s + 4 * row.1
    match symbols.find? (fun x => x.2.1 == row.2) with
    | none => false
    | some (dest,_,_) =>
      pc % 4 == dest % 4 && pc ≤ dest+134217728 && dest < pc+134217728

theorem all_fit (s : Slot) : fits s = true := by
  cases s <;> rfl

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (r : Abi.Relation)

theorem mir_eq :
    Codegen.accepts v p h a log l raw f (program r) =
      Codegen.mir v p h (Codegen.submitted a l) log := by
  rw [program_eq,Codegen.translation]

theorem game_eq :
    Codegen.accepts v p h a log l raw f (program r) =
      (DeepEndToEnd.verifyAttempt
        (ByteVerifier.attempt v (StatementVerifier.pub p h)
          (request p (Codegen.submitted a l)) log) log).isSome := by
  rw [program_eq,Codegen.toGame]

theorem decision_iff :
    let b := Codegen.submitted a l
    let s := wire p b
    Codegen.accepts v p h a log l raw f (program r) = true ↔
      Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
      ∃ d, NoritoScope.decode a.env s = some d ∧ gate v p h b log d = true := by
  rw [mir_eq,Codegen.mir_eq,decision,route_eq,MirTranslation.decode_frame]
  simp only [show (Codegen.submitted a l).env = a.env from rfl]
  cases eq : NoritoScope.decode a.env (wire p (Codegen.submitted a l)) with
  | none => simp
  | some d =>
    simp only [Option.any,Option.map_some]
    split <;> simp_all [and_assoc]

/-- Requiring actual capacity on the chosen decode path is equivalent
to running every reservation against the store and the allocator. -/
theorem storage_iff (alloc : Allocator) (t : Thread) (layout : NoritoScope.Layout)
    (archive start : Nat) (metered : Bool)
    (env : a.env = environment t layout archive metered) :
    let b := Codegen.submitted a l
    let s := wire p b
    (Codegen.accepts v p h a log l raw f (program r) = true ∧
      ∃ d, NoritoScope.decode a.env s = some d ∧ available alloc 0 (requests layout d) = true) ↔
    Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
    ∃ d, ((s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
      NoritoProof.limits s.policy.proof d = true) ∧ s.bytes.length - 40 ≤ archive ∧
      (storage alloc t s.bytes.length s.policy.allocation start (requests layout d)).1 = true) ∧
      gate v p h b log d = true := by
  dsimp only
  have main := decision_iff v p h a log l raw f r
  dsimp only at main
  rw [main]
  simp only [Runtime.Vec.admission alloc t layout archive start metered, ← env]
  constructor
  · rintro ⟨⟨x,y,d,hd,hg⟩,e,he,ha⟩
    obtain rfl := Option.some.inj (he.symm.trans hd)
    exact ⟨x,y,_,⟨hd,ha⟩,hg⟩
  · rintro ⟨x,y,d,⟨hd,ha⟩,hg⟩
    exact ⟨⟨x,y,d,hd,hg⟩,d,hd,ha⟩

end
end Fastpq.Security.Link
