import Fastpq.Security.BodyRoute
import Fastpq.Security.BodyLink
import Fastpq.Security.RuntimeLayout
import Fastpq.Security.FundedPayment

/-! The effect verifier can accept only after the serial driver visits
the children of every vector in the plan. The successful return checks all five
work-counter additions. On a typed call history those additions always fit. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(

namespace Fastpq.Security.NativePayment
open Native Implementation FieldRealization FixedAirInputs
open NoritoProof (Bytes)
noncomputable section
variable (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
    (l : Codegen.Segment) (m : NativeAdmission.Resources Bytes)

def completed :=
  let b := Codegen.submitted a l
  let s := Implementation.wire p b
  a.env = Runtime.environment m.thread m.layout m.archive m.metered ∧
  Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
  ∃ d, ((s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
    NoritoProof.limits s.policy.proof d = true) ∧ s.bytes.length - 40 ≤ m.archive ∧
    (ChildStorage.reserve m.read m.alloc m.thread s.bytes.length s.policy.allocation
      m.start m.layout d).1 = true) ∧ Implementation.gate v p h b log d = true

theorem completed_iff :
    completed v p h a log l m ↔ NativeAdmission.accepted v p h a log l m := by
  rw [← Payment.completed_iff]
  simp only [completed,Payment.completed,ChildStorage.reserve_iff]

theorem typed (ok : VerifierSchedule.Typed log) :
    completed v p h a log l m ∧ BodyRoute.normal v p h a log l = true ↔
      NativeAdmission.accepted v p h a log l m := by
  rw [completed_iff,BodyRoute.normal,BodyRoute.safe v p h a log _ ok,and_iff_left rfl]

theorem capacity (layout : m.layout = NoritoScope.native64) (ok : completed v p h a log l m) :
    ∃ d, a.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
      RuntimeLayout.total (Runtime.Vec.requests m.layout d) ≤ 664664 := by
  obtain ⟨_,_,_,d,⟨⟨encoded,fits,_⟩,_⟩,_⟩ := ok
  rw [layout,← RuntimeLayout.native_eq]
  exact ⟨d,encoded,fits,RuntimeLayout.requests_bound d fits⟩

/-- On the measured layout the success event is insensitive to differences
in allocator outcomes outside the bounded request set. -/
theorem allocation (layout : m.layout = NoritoScope.native64) (b : Runtime.Vec.Allocator)
    (grants : RuntimeLayout.Agrees m.alloc b) :
    completed v p h a log l m ↔ Payment.completed v p h a log l {m with alloc := b} := by
  simp only [completed,Payment.completed,layout]
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    exists_congr fun d => and_congr_left fun _ => and_congr_right fun valid =>
      and_congr_right fun _ => ?_
  exact RuntimeLayout.reserve_iff m.read m.alloc b grants _ _ _ _ d valid.2.1

/-- Current custody checks distinguish new credits from ordinary debits.
Only the former may consult a policy proposed in the current block. -/
def custody (w : TransferPolicy.World) (asset : TransferPolicy.Asset)
    (credit : Bool) (proposed : Option (Nat × Nat)) (protectedCredit : Bool) :=
  let initial := w.custody.isNone && credit && !w.privateFees
  let chosen := if initial then proposed else w.custody
  (initial && chosen.isNone) ||
    chosen.any (fun p => decide (asset.account ≠ p.1) || decide (asset.definition ≠ p.2)) ||
    !(if credit then protectedCredit else w.privateFees)

theorem debit (w k proposed protectedCredit) :
    custody w k false proposed protectedCredit = TransferPolicy.free w k := by
  simp [custody,TransferPolicy.free]

theorem authorized {fees text raw d x s} (g : FundedPayment.admitted fees text raw d x s)
    (proposed : Option (Nat × Nat)) (protectedCredit : Bool) :
    custody x.world x.source false proposed protectedCredit = true ∧
      TransferPolicy.Allowed x.world x.actor x.source ∧
      ValidationFee.Admitted fees.fees d.tx := by
  have gate := ((Bool.and_eq_true ..).mp g.1.1.2).2
  have allowed := ((TransferAdmission.gate_iff ..).mp gate).1
  rw [debit,TransferPolicy.free_iff]
  exact ⟨allowed.1,allowed,(ValidationFee.admit_iff ..).mp g.2.2⟩

end
end Fastpq.Security.NativePayment
