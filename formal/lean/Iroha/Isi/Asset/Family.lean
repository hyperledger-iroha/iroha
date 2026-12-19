import Iroha.Isi.Asset.NumericMint
import Iroha.Isi.Asset.NumericTransfer
import Iroha.Isi.Asset.BatchAtomic
import Iroha.Isi.Asset.BatchIndependent
import Iroha.Isi.Asset.OwnershipNftFee
import Iroha.Isi.Asset.OwnershipTrigger
import Iroha.Isi.Asset.OwnershipTriggerOutput
import Iroha.Isi.Asset.Metadata
import Iroha.Isi.Asset.FiTransfer
import Iroha.Isi.Asset.FiRegistry
import Iroha.Isi.Asset.FiHistorical
import Iroha.Isi.Asset.RetailDayActivation
import Iroha.Isi.Asset.RetailDayVariants
import Iroha.Isi.Asset.UidEnrollment
import Iroha.Isi.Asset.ControlsMaterialize
import Iroha.Isi.Asset.SpecCache
import Iroha.Isi.Asset.PreparedBalance
import Iroha.Isi.Asset.PaymentFinalCharge
import Iroha.Isi.Asset.PaymentFinalRewards
import Iroha.Isi.Asset.NumericFeeFrame
import Iroha.Isi.Asset.PrivacyAllowance
import Iroha.Isi.Asset.ControlsScope
import Iroha.Isi.Asset.FeeWriteOrder

/-! Closure of the A1 native instruction models on the shared ledger. Steps can thread different
family projections and authority contexts. Projecting away family tables permits extra paths;
the backing invariant therefore applies to every coherent embedding of these projections.
For a concrete Rust correspondence the numeric and maintenance domains are those of their modules. -/
namespace Iroha.Isi.Asset.Family

/-- One constructor per wire/variant, holding its actual decoded arguments. -/
inductive Command : {σ : Type} → Prog σ Unit → Prop
  | mintAsset (a k n) : Command (Numeric.Mint.exec a k n)
  | mintRepetitions (a id n) : Command (Repetitions.Mint.exec a id n)
  | burnAsset (a k n) : Command (Numeric.Burn.exec a k n)
  | burnRepetitions (a id n) : Command (Repetitions.Burn.exec a id n)
  | transferAsset (a k dst n) : Command (Numeric.Transfer.exec a k dst n)
  | transferDefinition (a s t d) : Command (Ownership.Definition.exec a s t d)
  | transferDomain (a s t d) : Command (Ownership.Domain.exec a s t d)
  | transferNft (id a s t) : Command (Ownership.Nft.Native.exec id a s t)
  | atomicBatch (a es) : Command (Batch.Atomic.exec a es)
  | independentBatch (a es) : Command (Batch.Independent.exec a es)
  | availability (rev incoming outgoing reason a dst d) :
      Command (Controls.Availability.run rev incoming outgoing reason a dst d)
  | blacklist (flag a dst d) : Command (Controls.Blacklist.run flag a dst d)
  | limits (ls a dst d) : Command (Controls.Limits.run ls a dst d)
  | holding (limit a dst d) : Command (Controls.Holding.run limit a dst d)
  | policy (a p) : Command (Uid.SetPolicy.exec a p)
  | reader (a r) : Command (Uid.SetReader.exec a r)
  | institution (a i) : Command (Uid.SetSystem.exec a i)
  | enrollment (a d) : Command (Uid.Activate.exec a d)
  | escrowReadScope (a k rev) : Command (Fi.initializeScope a k rev)
  | fi (a v) : Command (Fi.setFi a v)
  | attestation (a v) : Command (Fi.setAtt a v)
  | fiLink (a v rev) : Command (Fi.setLink a v rev)
  | fiTransfer (a i ctx) : Command (Fi.Transfer.exec a i ctx)
  | fiApprovalAssertion (a v n q) : Command (Fi.assertApproval a v n q)
  | fiTransferAssertion (a i f r x y q) : Command (Fi.assertTransfer a i f r x y q)
  | fiReceiptAssertion (a q) : Command (Fi.assertHistory a q)
  | activateRetail (a i p) : Command (RetailDay.Activate.exec a i p)
  | mintReserve (a d r n h) : Command (RetailDay.MintToReserve.run a d r n h)
  | burnReserve (a d r n h) : Command (RetailDay.BurnReserve.run a d r n h)
  | creditRetail (a d r n h) : Command (RetailDay.CreditRetail.run a d r n h)
  | defundRetail (a d r n h) : Command (RetailDay.DefundRetail.run a d r n h)
  | setMetadata (a k key v) : Command (Metadata.Set.exec a k key v)
  | removeMetadata (a k key) : Command (Metadata.Remove.exec a k key)

/-- Successful handler effects commit to the next ledger. A rejection discards that overlay. -/
inductive Step (ks : List AssetKey) : Ledger → Ledger → Prop
  | commit {σ : Type} {p : Prog σ Unit} (cmd : Command p) (w v : World σ)
      (ok : p.run w = .ok ((),v)) (cover : ∀ k ∈ touchedKeys (p.trace w), k ∈ ks) :
      Step ks w.ledger v.ledger
  | reject {σ : Type} {p : Prog σ Unit} (cmd : Command p) (w : World σ) (e : Err)
      (failed : p.run w = .error e) : Step ks w.ledger w.ledger

inductive Reach (ks : List AssetKey) (initial : Ledger) : Ledger → Prop
  | start : Reach ks initial initial
  | next {l m} (prior : Reach ks initial l) (step : Step ks l m) : Reach ks initial m

/-- All A1 model traces preserve backing on a duplicate-free, complete key set. This includes
arbitrary interleavings of mint, burn, fee-bearing movement and metadata/authority updates. -/
theorem Reach.backed {ks initial final} (reach : Reach ks initial final)
    (distinct : ks.Nodup) (backed : initial.Backed ks) : final.Backed ks := by
  induction reach with
  | start => exact backed
  | next _ step ih =>
    cases step with
    | commit _ _ _ ok cover => exact run_backed ok distinct cover ih
    | reject => exact ih

end Iroha.Isi.Asset.Family
