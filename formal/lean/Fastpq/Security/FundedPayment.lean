import Fastpq.Security.ValidationFee

/-! Bind the ordinary payment and its fee quote to the same block, selected
execution call and original monetary terms. A header-time lookup and ledger
queries are supplied independently of the witness. Arrival time belongs to
transaction freshness. The retail deadline uses block creation time.

This relation stops at stateful fee admission. The ledger's later collection,
assessment reconciliation and rollback rules are separate stages. -/

-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_stateful_admission(
-- Rust: crates/iroha_core/src/state.rs::pub fn block_height(&self) -> u64
-- Rust: crates/iroha_core/src/state.rs::pub fn block_unix_timestamp_ms(&self) -> u64
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_owned_fastpq_source_inventory(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn fee_metered_bytes(

namespace Fastpq.Security.FundedPayment
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open TransferAdmission (Request)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

structure Context where
  fees : ValidationFee.Context
  /-- Creation time in milliseconds, projected from the authenticated header
  of the identified block. The captured transcript omits this field. -/
  blockTime : SourceAdmission.Hash → Option UInt64

def vault (f : Context) :=
  f.fees.captured.map fun p => (p.custody,p.currency)

def link (f : Context) (d : Evidence) (x : Request) : Bool :=
  decide (f.fees.network = d.block.source.network) &&
  decide (f.fees.height = d.block.source.height) &&
  decide (f.blockTime d.block.hash = some f.fees.timeMs) &&
  decide (f.fees.route = some d.origin.tape.entry.dataSpace) &&
  decide (x.world.privateFees = f.fees.privateSponsorship) &&
  decide (x.world.custody = vault f)

def Bound (f : Context) (d : Evidence) (x : Request) :=
  f.fees.network = d.block.source.network ∧ f.fees.height = d.block.source.height ∧
  f.blockTime d.block.hash = some f.fees.timeMs ∧
  f.fees.route = some d.origin.tape.entry.dataSpace ∧
  x.world.privateFees = f.fees.privateSponsorship ∧ x.world.custody = vault f

theorem link_iff (f d x) : link f d x = true ↔ Bound f d x := by
  simp only [link,Bound,Bool.and_eq_true,decide_eq_true_eq,and_assoc]

def admitted (f : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (s : StatementBinding.Source) :=
  Payment.admitted text raw d x s ∧ link f d x = true ∧
    ValidationFee.admit f.fees d.tx = .accepted

variable {f : Context} {text : Payment.Text} {raw : Bytes} {d : Evidence} {x : Request}
  {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : LedgerRows.Columns}

/-- The payer and caps are projected from the exact signed bytes. The
block-size bound and the per-byte price use different wire lengths. -/
def SignedTerms (f : Context) (raw : Bytes) (d : Evidence) (x : Request) :=
  ∃ e y, SignedWire.Valid e ∧ raw = SignedWire.encode e ∧ PayloadWire.Valid y ∧
    e.payload = PayloadWire.encode y ∧ PayloadWire.project y = d.tx.payload ∧
    y.network = f.fees.network ∧ TransactionAuth.actorId y.authority = x.actor ∧
    d.tx.payload.charges = y.fees.limits.map FeeWire.Charge.limit ∧
    d.tx.payload.gas = y.fees.gas ∧ d.tx.payload.metadata = y.entries ∧
    ValidationFee.metered d.tx = (PayloadWire.encode y).length + 90 ∧
    40 + (raw.length - 1) ≤ d.env.maxTxBytes.toNat

theorem captured (g : admitted f text raw d x s) :
    f.fees.network = d.origin.tape.source.network ∧
    f.fees.height = d.origin.tape.source.height ∧ f.fees.height = d.env.height ∧
    f.fees.route = some d.origin.leaf.entry.dataSpace := by
  have prep := ((Bool.and_eq_true ..).mp g.1.1.2).1
  have checked := ((Bool.and_eq_true ..).mp ((Bool.and_eq_true ..).mp prep).1).1
  obtain ⟨_,_,entry,source,_⟩ := AuthenticatedExecution.origin checked
  have height := of_decide_eq_true ((Bool.and_eq_true ..).mp checked).2
  obtain ⟨net,ht,_,route,_⟩ := (link_iff ..).mp g.2.1
  change d.origin.tape.source = d.block.source at source
  change d.origin.tape.entry = d.origin.leaf.entry at entry
  change d.env.height = d.block.source.height at height
  rw [source,← entry]
  exact ⟨net,ht,ht.trans height.symm,route⟩

theorem signed_terms (g : admitted f text raw d x s) : SignedTerms f raw d x := by
  obtain ⟨e,y,he,rawEq,hy,bytes,_,projection,_,net,actor,_,_,_,limit,_⟩ := Payment.message g.1
  obtain ⟨e',he',rawEq',meter⟩ := ValidationFee.metered_wire g.1.1.1
  have same := SignedWire.unique he he' (rawEq.symm.trans rawEq')
  change ValidationFee.metered d.tx = e'.payload.length + 90 at meter
  rw [← same,bytes] at meter
  exact ⟨e,y,he,rawEq,hy,bytes,projection,net.trans (captured g).1.symm,actor,
    congrArg TransactionAuth.Payload.charges projection.symm,
    congrArg TransactionAuth.Payload.gas projection.symm,
    congrArg TransactionAuth.Payload.metadata projection.symm,meter,limit⟩

/-- When sponsorship is active, the ordinary source cannot debit the
policy's own custody balance. The same policy prices the signed call. -/
theorem custody (g : admitted f text raw d x s) :
    ∃ q scope, f.fees.captured = some q ∧ f.fees.root = .ok scope ∧
      ValidationFee.Priced f.fees d.tx q scope ∧ x.world.custody = some (q.custody,q.currency) ∧
      (f.fees.privateSponsorship = true →
        x.source.account ≠ q.custody ∨ x.source.definition ≠ q.currency) := by
  obtain ⟨_,⟨q,hq,_,scope,hs,hp⟩,_⟩ := (ValidationFee.admit_iff ..).mp g.2.2
  obtain ⟨_,_,_,_,enabled,pair⟩ := (link_iff ..).mp g.2.1
  rw [vault,hq,Option.map_some] at pair
  refine ⟨q,scope,hq,hs,hp,pair,?_⟩
  have gate := ((Bool.and_eq_true ..).mp g.1.1.2).2
  have allowed := ((TransferAdmission.gate_iff ..).mp gate).1.1
  rw [enabled,pair] at allowed
  intro on
  simpa [on] using allowed

def Corresponds (f : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet)
    (s : StatementBinding.Source) (r : LedgerRows.Columns) :=
  Payment.Corresponds text raw d x v p sheet s r ∧ Bound f d x ∧
    ValidationFee.Admitted f.fees d.tx ∧ SignedTerms f raw d x

theorem every_witness :
    admitted f text raw d x s ∧ LedgerRows.Witness v p sheet s.fixed.statement r ↔
      Corresponds f text raw d x v p sheet s r := by
  constructor
  · rintro ⟨g,w⟩
    exact ⟨Payment.every_witness.mp ⟨g.1,w⟩,(link_iff ..).mp g.2.1,
      (ValidationFee.admit_iff ..).mp g.2.2,signed_terms g⟩
  · rintro ⟨payment,bound,funded,_⟩
    obtain ⟨g,w⟩ := Payment.every_witness.mpr payment
    exact ⟨⟨g,(link_iff ..).mpr bound,(ValidationFee.admit_iff ..).mpr funded⟩,w⟩

theorem pointwise (g : admitted f text raw d x s) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔
      ∃ r, Corresponds f text raw d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

end Fastpq.Security.FundedPayment
