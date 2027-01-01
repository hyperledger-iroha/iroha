import Fastpq.Security.AdmittedGame
import Fastpq.Security.EffectSelection
import Fastpq.Security.SourceManifest
import Fastpq.Security.LoadedImage
import Fastpq.Security.RuntimeHistory
import Fastpq.Security.CapturedArchive
import Fastpq.Security.CapturedWire

/-! Composition for the ordinary, single-instruction external transfer.
The caller checks the frozen block, the archive and the signed payload
independently of the proof verifier. A private trace is related to that
same request and to the two roots of the selected effect. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn verify_finalized_source(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn offers_original(&self)
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(

namespace Fastpq.Security.AuthenticatedExecution
open FieldRealization FixedAirInputs
open TransferAdmission (Request)
open LedgerRows (Columns Witness)
noncomputable section
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

structure Evidence where
  env : TransactionAuth.Environment
  tx : TransactionAuth.Signed
  action : TransactionAuth.Transfer
  block : CapturedWire.Block
  capture : CapturedWire.Capture
  archive : CapturedArchive.Archive EffectSelection.Record
  codec : SourceManifest.Codec
  origin : EffectSelection.Origin
  index : Nat
  ordinal : UInt32

def custody (d : Evidence) : Bool :=
  CapturedWire.check d.capture d.block &&
  decide (d.archive.pool = d.capture.pool) &&
  decide (SourceManifest.build d.codec d.block.source d.archive.inventory d.archive.leaves =
    some d.capture.manifestBytes) &&
  CapturedArchive.check d.archive d.index d.origin.leaf d.origin.tape &&
  decide (d.env.height = d.block.source.height)

def prepared (d : Evidence) (x : Request) : Bool :=
  custody d &&
  TransactionAuth.check d.env d.tx d.block.source.network d.origin.leaf.entry.hash x.actor d.action &&
  EffectSelection.binding d.origin d.ordinal x d.action

def Prepared (d : Evidence) (x : Request) : Prop :=
  CapturedWire.Matches d.capture d.block ∧ d.archive.pool = d.capture.pool ∧
  SourceManifest.Sealed d.codec d.block.source d.archive.inventory d.archive.leaves
    d.capture.manifestBytes ∧
  CapturedArchive.admit d.archive = true ∧
  CapturedArchive.entry d.archive d.index = some (d.origin.leaf,d.origin.tape) ∧
  d.env.height = d.block.source.height ∧
  TransactionAuth.Authenticated d.env d.tx d.block.source.network d.origin.leaf.entry.hash
    x.actor d.action ∧ EffectSelection.Bound d.origin d.ordinal x d.action

theorem prepared_iff (d x) : prepared d x = true ↔ Prepared d x := by
  simp only [prepared,custody,Prepared,Bool.and_eq_true,decide_eq_true_eq,CapturedWire.check_iff,
    CapturedArchive.check_iff,SourceManifest.build_iff,TransactionAuth.check_iff,
    EffectSelection.binding_iff,and_assoc]

variable {d : Evidence} {x : Request}

/-- The dense leaf number and the (possibly sparse) entrypoint number
refer to the same call. The archive supplies its original tape. -/
theorem origin (h : custody d = true) :
    SourceManifest.Located d.block.source d.archive.inventory d.index d.index d.origin.leaf ∧
    d.archive.inventory[d.origin.leaf.entryIndex.toNat]? = some d.origin.tape.entry ∧
    d.origin.tape.entry = d.origin.leaf.entry ∧ d.origin.tape.source = d.block.source ∧
    d.origin.leaf.count.toNat = d.origin.tape.effects.length ∧
    d.archive.digest d.origin.tape = some d.origin.leaf.digest ∧
    d.block.certified = d.capture.wire.transcripts := by
  simp only [custody,Bool.and_eq_true,decide_eq_true_eq,and_assoc] at h
  obtain ⟨wire,_,built,admit,_⟩ := h
  obtain ⟨_,atLeaf,_,inv,source,count,digest⟩ := CapturedArchive.check_spec _ _ _ _ admit
  have loc := (SourceManifest.selected built atLeaf).1
  exact ⟨loc,inv,Option.some.inj (inv.symm.trans loc.2.2.2.2.1),source.trans loc.1,
    count,digest,(CapturedWire.certified _ _ wire).1⟩

open TransactionAuth in
theorem authenticated (h : prepared d x = true) :
    ∃ key, d.tx.witness = .ed25519 key ∧ d.env.decodeEd key = some key ∧
      accountBytes d.env key = d.tx.payload.authority.toList ∧
      d.env.verifyEd key (hash d.env d.tx.payloadBytes) d.tx.signature = true ∧
      d.env.encode d.tx.payload = some d.tx.payloadBytes ∧
      d.env.decode d.tx.payloadBytes = some d.tx.payload ∧
      d.tx.payload.domain = some d.origin.tape.source.network ∧
      actorId d.tx.payload.authority = x.actor ∧ d.tx.payload.instructions = [.transfer d.action] ∧
      hash d.env (external d.tx.payloadBytes) = d.origin.tape.entry.hash ∧
      Fresh d.env d.tx.payload d.origin.tape.entry.hash ∧
      d.origin.tape.effects[d.ordinal.toNat]? = some (EffectSelection.expected d.origin d.ordinal x) := by
  simp only [prepared,Bool.and_eq_true] at h
  obtain ⟨_,_,entry,source,_⟩ := origin h.1.1
  obtain ⟨key,k,a,b,c,e,f,g,i,j,l,m⟩ := signed_transfer h.1.2
  rw [entry,source]
  exact ⟨key,k,a,b,c,e,f,g,i,j,l,m,((EffectSelection.binding_iff ..).mp h.2).2.2.2.2.1⟩

theorem reject_replay (seen : d.env.seen d.origin.tape.entry.hash = true) :
    prepared d x = false := by
  cases h : prepared d x with
  | false => rfl
  | true =>
    obtain ⟨_,_,_,_,_,_,_,_,_,_,_,fresh,_⟩ := authenticated h
    exact absurd seen (by rw [fresh.1]; decide)

def gate (d : Evidence) (x : Request) (s : StatementBinding.Source) :=
  prepared d x && TransferAdmission.gate x s

def Corresponds (d : Evidence) (x : Request) (v : Verifier.Profile Base Extension)
    (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet) (s : StatementBinding.Source)
    (r : Columns) := Prepared d x ∧ TransferAdmission.Corresponds x v p sheet s r

variable {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : Columns}

theorem every_witness :
    gate d x s = true ∧ Witness v p sheet s.fixed.statement r ↔ Corresponds d x v p sheet s r := by
  rw [gate,Bool.and_eq_true,prepared_iff,and_assoc,TransferAdmission.every_witness]
  rfl

theorem pointwise (g : gate d x s = true) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔ ∃ r, Corresponds d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

/-- A common admitted submission fixes the ordinal and the complete
framed batch even if the two callers constructed their evidence separately. -/
theorem same_segment {d' x'} (l : gate d x s = true) (r : gate d' x' s = true) :
    EffectSelection.batch d.origin = EffectSelection.batch d'.origin ∧ d.ordinal = d'.ordinal := by
  simp only [gate,prepared,Bool.and_eq_true,EffectSelection.binding_iff,TransferAdmission.gate_iff]
    at l r
  exact EffectSelection.same_context l.1.2 r.1.2
    (Option.some.inj (l.2.2.1.2.1.symm.trans r.2.2.1.2.1))

end
end Fastpq.Security.AuthenticatedExecution
